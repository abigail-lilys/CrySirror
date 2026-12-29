// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_image::clip_triangle::{self, Cull as Winding, Vertex};
use glam::Vec2;
#[derive(Default)]
pub(crate) struct Commands {
    pub(crate) sky: BTreeSet<i32>,
    pub(crate) order: BTreeMap<i32, Vec<i32>>,
    /// Light modes each renderer of a camera was drawn with.
    pub(crate) modes: BTreeMap<i32, std::collections::HashMap<i32, Vec<std::sync::Arc<Vec<String>>>>>,
    /// Light indices of a camera's renderers, through the cull's index map.
    pub(crate) lights: BTreeMap<i32, std::collections::HashMap<i32, std::sync::Arc<[i32]>>>,
    /// Post effects of each camera that renders with them.
    pub(crate) post: BTreeMap<i32, static_world::volumes::universal::Post>,
}
impl Commands {
    /// The modes of one renderer, in draw order without repeats.
    pub(crate) fn modes_of(&self, camera: i32, renderer: i32) -> Vec<String> {
        let mut out = Vec::<String>::new();
        for mode in self.modes.get(&camera).and_then(|m| m.get(&renderer)).into_iter().flatten().flat_map(|m| m.iter()) {
            if !targets::auxiliary(mode) && !out.contains(mode) {
                out.push(mode.clone());
            }
        }
        out
    }
}
pub(super) struct Pass {
    pub(super) previous: Option<i32>,
    attachments: BTreeMap<i32, Option<i32>>,
    resolves: Vec<(i32, i32)>,
    read_only: bool,
}
#[derive(Copy, Clone, PartialEq)]
pub(super) struct State {
    cull: Winding,
    depth: i32,
    write: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            cull: Winding::None,
            depth: 4,
            write: true,
        }
    }
}
pub(super) fn state(vm: &Runtime, value: &Value) -> R<State> {
    let mut s = State::default();
    let mask = member(vm, value, "m_Mask")?.as_i32()?;
    if mask & !6 != 0 {
        return Err(host(
            "SRP blend/stencil overrides require programmable target support",
        ));
    }
    if mask & 2 != 0 {
        let r = member(vm, value, "m_RasterState")?;
        s.cull = match member(vm, &r, "m_CullingMode")?.as_i32()? {
            0 => Winding::None,
            1 => Winding::Clockwise,
            2 => Winding::CounterClockwise,
            _ => return Err(host("unknown SRP cull mode")),
        };
    }
    if mask & 4 != 0 {
        let d = member(vm, value, "m_DepthState")?;
        s.write = member(vm, &d, "m_WriteEnabled")?.as_i32()? != 0;
        s.depth = member(vm, &d, "m_CompareFunction")?.as_i32()?;
    }
    Ok(s)
}
fn compare(mode: i32, z: f32, d: f32) -> bool {
    match mode {
        0 | 8 => true,
        2 => z < d,
        3 => z == d,
        4 => z <= d,
        5 => z > d,
        6 => z != d,
        7 => z >= d,
        _ => false,
    }
}
pub(super) fn draw_mesh(
    e: &Engine,
    vm: &mut Runtime,
    target: i32,
    vp: Mat4,
    ids: &[(i32, State)],
    override_id: i32,
    shadow: bool,
) -> R<()> {
    let mut dst = material::cpu_pixels(e, target)?;
    let w = dst.width as usize;
    let h = dst.height as usize;
    let mut depth = vec![1.; w * h];
    for &(id, state) in ids {
        let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
            continue;
        };
        let mesh = mesh::mesh(e, mid)?;
        let mvp = vp * transform(e, id)?;
        let mats = renderer::shared_materials(e, vm, id)?;
        for (n, sub) in mesh.submeshes.iter().enumerate() {
            if sub.topology != 0 {
                return Err(host("SRP target requires triangle topology"));
            }
            let mat = if override_id != 0 {
                Some(override_id)
            } else {
                mats.get(n).copied().flatten()
            };
            let data = mat.map(|m| material::material(e, vm, m)).transpose()?;
            let tint = data
                .as_ref()
                .and_then(|m| m.colors.get("_Color"))
                .copied()
                .unwrap_or(Vec4::ONE);
            let tex = data
                .as_ref()
                .and_then(|m| m.textures.get("_MainTex")?.texture)
                .map(|t| material::cpu_pixels(e, t))
                .transpose()?;
            let vertex = |i: u32| -> R<Vertex<6>> {
                let index =
                    i.checked_add(sub.base_vertex)
                        .ok_or_else(|| host("mesh index overflow"))? as usize;
                let p = mesh
                    .positions
                    .get(index)
                    .ok_or_else(|| host("invalid SRP vertex index"))?;
                let uv = mesh.uv[0].get(index).copied().unwrap_or_default();
                let [r, g, b, a] = mesh.colors.get(index).copied().unwrap_or([1.; 4]);
                Ok(Vertex {
                    clip: (mvp * p.extend(1.)).to_array(),
                    attributes: [r, g, b, a, uv.x, uv.y],
                })
            };
            let rgba = std::sync::Arc::make_mut(&mut dst.rgba);
            for t in sub.indices.chunks_exact(3) {
                clip_triangle::rasterize(
                    [vertex(t[0])?, vertex(t[1])?, vertex(t[2])?],
                    w,
                    h,
                    state.cull,
                    |i, z, v, _, _| {
                        if !compare(state.depth, z, depth[i]) {
                            return;
                        }
                        if state.write {
                            depth[i] = z
                        }
                        let out = &mut rgba[i * 4..i * 4 + 4];
                        if shadow {
                            let value = (z.clamp(0., 1.) * 255.).round() as u8;
                            out.copy_from_slice(&[value, value, value, 255]);
                            return;
                        }
                        let source = if let Some(tex) = &tex {
                            let x = (v[4].rem_euclid(1.) * tex.width as f32) as usize;
                            let y = ((1. - v[5]).rem_euclid(1.) * tex.height as f32) as usize;
                            let j = (y.min(tex.height as usize - 1) * tex.width as usize
                                + x.min(tex.width as usize - 1))
                                * 4;
                            &tex.rgba[j..j + 4]
                        } else {
                            &[255u8; 4][..]
                        };
                        for k in 0..4 {
                            out[k] = (source[k] as f32 * tint[k] * v[k]).round() as u8
                        }
                    },
                );
            }
        }
    }
    let mut g = e.gfx()?;
    dst.revision = g.revision();
    g.textures.insert(target, dst);
    g.texture_updated(target);
    Ok(())
}
pub(super) fn validate(e: &Engine, key: isize) -> R<()> {
    let g = e.gfx()?;
    if !g.srp.running || key != g.srp.epoch {
        return Err(host("invalid or expired ScriptableRenderContext"));
    }
    Ok(())
}
fn begin(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    validate(e, a[0].as_native_int()?)?;
    let (w, h, samples) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?);
    if w <= 0 || h <= 0 || !matches!(samples, 1 | 2 | 4 | 8) || e.gfx()?.srp.pass.is_some() {
        return Err(host("invalid or nested SRP render pass"));
    }
    let mut colors = vm.array_values(&a[4])?;
    let count = colors.len();
    if !a[5].is_null() {
        colors.push(a[5].clone())
    }
    if colors.is_empty() {
        return Err(host("empty SRP render pass"));
    }
    let mut pass = Pass {
        previous: e.gfx()?.active_render_texture,
        attachments: BTreeMap::new(),
        resolves: vec![],
        read_only: false,
    };
    let mut first = None;
    let mut clear = vec![];
    for (slot, v) in colors.iter().enumerate() {
        let id = e.world()?.id(v)?;
        let (f, _) = props::component_fields(e, id)?;
        let texture = |key: &str| {
            f.fields(key)?
                .int("m_InstanceID")
                .map(|i| i as i32)
                .filter(|i| *i != 0)
        };
        let target = texture("loadStoreTarget");
        if pass.attachments.insert(id, target).is_some() {
            return Err(host("duplicate render attachment"));
        }
        if let Some(target) = target {
            if material::texture_size(e, target)? != (w, h) {
                return Err(host("SRP attachment dimensions disagree"));
            }
            if slot == 0 {
                first = Some(target)
            }
            if f.int("loadAction") == Some(1) {
                let c = if slot >= count {
                    [f.float("clearDepth").unwrap_or(1.) as f32; 4]
                } else {
                    f.components("clearColor")
                        .and_then(|c| c.try_into().ok())
                        .unwrap_or([0.; 4])
                };
                clear.push((target, c));
            }
            if matches!(f.int("storeAction"), Some(1 | 2))
                && let Some(dst) = texture("resolveTarget")
            {
                pass.resolves.push((target, dst))
            }
        }
    }
    for (target, color) in clear {
        rendertexture::clear_color(e, target, color)?
    }
    rendertexture::bind_target(e, first)?;
    e.gfx()?.srp.pass = Some(pass);
    Ok(None)
}
fn subpass(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    validate(e, a[0].as_native_int()?)?;
    let colors = vm.array_values(&a[1])?;
    let inputs = if a[2].is_null() {
        vec![]
    } else {
        vm.array_values(&a[2])?
    };
    let ids = colors
        .iter()
        .chain(&inputs)
        .map(|v| e.world()?.id(v))
        .collect::<R<Vec<_>>>()?;
    let mut g = e.gfx()?;
    let pass = g
        .srp
        .pass
        .as_mut()
        .ok_or_else(|| host("subpass without render pass"))?;
    if ids.iter().any(|id| !pass.attachments.contains_key(id)) {
        return Err(host("unbound SRP attachment"));
    }
    if colors.len() > 1 {
        return Err(host("simultaneous SRP color outputs unavailable"));
    }
    pass.read_only = a[3].as_i32()? != 0;
    let target = if colors.is_empty() {
        None
    } else {
        pass.attachments[&ids[0]]
    };
    drop(g);
    rendertexture::bind_target(e, target)?;
    Ok(None)
}
/// One 2019 AttachmentDescriptor: load/store actions, the load-store and
/// resolve render textures (None: the camera target) and clear values.
pub(super) struct Attachment {
    pub(super) load: i32,
    pub(super) store: i32,
    pub(super) target: Option<i32>,
    pub(super) resolve: Option<i32>,
    pub(super) clear: [f32; 4],
    pub(super) depth: f32,
}
/// 2019 BeginRenderPass: attachments are addressed by index; `depth`
/// names the depth attachment.
pub(super) fn begin_indexed(e: &Engine, size: [i32; 3], attachments: Vec<Attachment>, depth: Option<usize>) -> R<()> {
    let [w, h, samples] = size;
    if w <= 0 || h <= 0 || !matches!(samples, 1 | 2 | 4 | 8) || e.gfx()?.srp.pass.is_some() {
        return Err(host("invalid or nested SRP render pass"));
    }
    if attachments.is_empty() || depth.is_some_and(|d| d >= attachments.len()) {
        return Err(host("empty SRP render pass or depth attachment out of range"));
    }
    let mut pass = Pass {
        previous: e.gfx()?.active_render_texture,
        attachments: BTreeMap::new(),
        resolves: vec![],
        read_only: false,
    };
    let mut clear = vec![];
    for (slot, a) in attachments.iter().enumerate() {
        pass.attachments.insert(slot as i32, a.target);
        let Some(target) = a.target else { continue };
        if material::texture_size(e, target)? != (w, h) {
            return Err(host("SRP attachment dimensions disagree"));
        }
        if a.load == 1 {
            clear.push((target, if Some(slot) == depth { [a.depth; 4] } else { a.clear }));
        }
        if matches!(a.store, 1 | 2) && let Some(dst) = a.resolve {
            pass.resolves.push((target, dst))
        }
    }
    for (target, color) in clear {
        rendertexture::clear_color(e, target, color)?
    }
    let first = attachments.first().and_then(|a| a.target);
    rendertexture::bind_target(e, first)?;
    e.gfx()?.srp.pass = Some(pass);
    Ok(())
}
/// 2019 BeginSubPass over attachment indices of the open pass.
pub(super) fn subpass_indexed(e: &Engine, colors: &[i32], inputs: &[i32], read_only: bool) -> R<()> {
    let mut g = e.gfx()?;
    let pass = g.srp.pass.as_mut().ok_or_else(|| host("subpass without render pass"))?;
    if colors.iter().chain(inputs).any(|i| !pass.attachments.contains_key(i)) {
        return Err(host("unbound SRP attachment"));
    }
    if colors.len() > 1 {
        return Err(host("simultaneous SRP color outputs unavailable"));
    }
    pass.read_only = read_only;
    let target = colors.first().and_then(|i| pass.attachments[i]);
    drop(g);
    rendertexture::bind_target(e, target)
}
/// Close the open pass: restore the previous target and resolve.
pub(super) fn end_pass(e: &Engine) -> R<()> {
    let pass = e.gfx()?.srp.pass.take().ok_or_else(|| host("no active SRP pass"))?;
    rendertexture::bind_target(e, pass.previous)?;
    for (src, dst) in pass.resolves {
        graphics::blit(e, Some(src), Some(dst), Vec2::ONE, Vec2::ZERO)?
    }
    Ok(())
}
fn end(e: &Engine, _: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    validate(e, a[0].as_native_int()?)?;
    let pass = e
        .gfx()?
        .srp
        .pass
        .take()
        .ok_or_else(|| host("no active SRP pass"))?;
    rendertexture::bind_target(e, pass.previous)?;
    for (src, dst) in pass.resolves {
        graphics::blit(e, Some(src), Some(dst), Vec2::ONE, Vec2::ZERO)?
    }
    Ok(None)
}
/// How a draw's render-type state map is keyed: 2018 property ids of the
/// material RenderType tag, 2019 `ShaderTagId` ids of the same tag.
#[derive(Clone)]
pub(super) enum RenderTypeKey {
    Property,
    Tag,
    /// 2020.2: an upper-case sub-shader (or, if set, pass) tag name.
    Named(String, bool),
}
/// One DrawRenderers request over a live cull.
#[derive(Clone)]
pub(super) struct DrawRequest {
    pub(super) handle: isize,
    pub(super) flags: i32,
    pub(super) origin: Vec3,
    pub(super) queues: (i32, i32),
    pub(super) layers: i32,
    pub(super) render_mask: i32,
    pub(super) override_id: i32,
    pub(super) states: BTreeMap<i32, State>,
    pub(super) keyed: RenderTypeKey,
    /// Light modes drawn, in order; empty where the caller cannot tell.
    pub(super) modes: Vec<String>,
}
impl DrawRequest {
    pub(super) fn selects(&self, o: &Item) -> bool {
        self.layers & 1i32.wrapping_shl(o.layer as u32) != 0
            && self.render_mask & o.render_mask != 0
            && (self.queues.0..=self.queues.1).contains(&o.queue)
    }
}
fn draws(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    validate(e, member(vm, &a[0], "m_Ptr")?.as_native_int()?)?;
    let handle = member(vm, &a[1], "m_CullResults")?.as_native_int()?;
    let sort = member(vm, &a[2], "sorting")?;
    let flags = member(vm, &sort, "flags")?.as_i32()?;
    let origin = e.layouts.vec3(vm, &member(vm, &sort, "cameraPosition")?)?;
    let range = member(vm, &a[3], "m_RenderQueueRange")?;
    let lo = member(vm, &range, "min")?.as_i32()?;
    let hi = member(vm, &range, "max")?.as_i32()?;
    let layers = member(vm, &a[3], "m_LayerMask")?.as_i32()?;
    let render_mask = member(vm, &a[3], "m_RenderingLayerMask")?.as_i32()?;
    let override_id = member(vm, &a[2], "m_OverrideMaterialInstanceId")?.as_i32()?;
    let mut states = BTreeMap::new();
    if a.len() == 5 {
        states.insert(0, state(vm, &a[4])?);
    }
    if a.len() == 6 {
        let list = vm.array_values(&a[4])?;
        let count = a[5].as_i32()? as usize;
        for item in list
            .get(..count)
            .ok_or_else(|| host("short SRP state map"))?
        {
            states.insert(
                member(vm, item, "m_RenderTypeID")?.as_i32()?,
                state(vm, &member(vm, item, "m_StateBlock")?)?,
            );
        }
    }
    execute_draw(e, vm, DrawRequest {
        handle, flags, origin, queues: (lo, hi), layers, render_mask, override_id, states,
        keyed: RenderTypeKey::Property,
        modes: Vec::new(),
    })?;
    Ok(None)
}
pub(super) fn execute_draw(e: &Engine, vm: &mut Runtime, r: DrawRequest) -> R<()> {
    draw_prepared(e,vm,r,None)
}
fn draw_prepared(e:&Engine,vm:&mut Runtime,r:DrawRequest,job:Option<prepare::Preparation>)->R<()> {
    let g = e.gfx()?;
    let output = g.srp.output;
    let auxiliary = !r.modes.is_empty() && r.modes.iter().all(|m| targets::auxiliary(m));
    if output == targets::Output::Internal || (output != targets::Output::Unset && auxiliary) {
        return Ok(());
    }
    let p = &g.srp;
    let c = p.get(r.handle)?;
    let filter = prepare::Filter::Draw(r);
    let selected = match job {
        Some(job) => job.submitted(&c.objects, &filter)?,
        None => filter.select(&c.objects).into(),
    };
    let prepare::Filter::Draw(r) = filter else { unreachable!() };
    let ids = selected.iter().map(|&i| c.objects[i].id).collect::<Vec<_>>();
    let target = match output {
        targets::Output::Unset => g.active_render_texture,
        targets::Output::Texture(id) => Some(id),
        _ => None,
    };
    let (cam, vp) = (c.camera, c.vp);
    let read_only = p.pass.as_ref().is_some_and(|p| p.read_only);
    drop(g);
    let DrawRequest { handle, override_id, states, keyed, modes: r_modes, .. } = r;
    if let Some(target) = target {
        let mut draws = vec![];
        for id in ids {
            let mut s = states.get(&0).copied().unwrap_or_default();
            if !states.is_empty()
                && let Some(mat) = renderer::shared_materials(e, vm, id)?
                    .into_iter()
                    .flatten()
                    .next()
            {
                let tag = match &keyed {
                    RenderTypeKey::Named(name, pass) => material::shader_tag(e, vm, mat, name, *pass)?,
                    _ => material::shader_tag(e, vm, mat, "RENDERTYPE", false)?,
                };
                if let Some(tag) = tag {
                    let key = match keyed {
                        RenderTypeKey::Property => e.gfx()?.property_id(&tag),
                        _ => material::tag_id(&tag)?,
                    };
                    if let Some(&v) = states.get(&key) {
                        s = v
                    }
                }
            }
            if read_only {
                s.write = false
            }
            draws.push((id, s))
        }
        draw_mesh(e, vm, target, vp, &draws, override_id, false)?;
    } else {
        if override_id != 0 {
            e.warn("A pipeline draws scene objects again with an override material, which is not shown");
            return Ok(());
        }
        if states.values().any(|s| *s != State::default()) {
            e.warn("A pipeline overrides the depth or cull state of scene objects, which keep their shader's state");
        }
        let mut g = e.gfx()?;
        if !r_modes.is_empty() {
            let modes = std::sync::Arc::new(r_modes);
            let drawn = g.srp.draws.modes.entry(cam).or_default();
            for id in &ids {
                drawn.entry(*id).or_default().push(modes.clone());
            }
        }
        let p = &mut g.srp;
        if let Some(cull) = p.culls.get(&handle) {
            let drawn: std::collections::HashSet<i32> = ids.iter().copied().collect();
            let lights = p.draws.lights.entry(cam).or_default();
            for o in cull.objects.iter().filter(|o| drawn.contains(&o.id)) {
                let own: Vec<i32> = o.lights.iter().filter_map(|&i| cull.map.get(i).copied()).filter(|n| *n >= 0).collect();
                if !own.is_empty() {
                    lights.insert(o.id, own.into());
                }
            }
        }
        p.draws.order.entry(cam).or_default().extend(ids);
    }
    Ok(())
}
pub(super) fn call(e: &Engine, vm: &mut Runtime, a: &[Value], name: &str) -> R<Option<Value>> {
    validate(e, member(vm, &a[0], "m_Ptr")?.as_native_int()?)?;
    match name {
        "ExecuteCommandBuffer_Internal" | "ExecuteCommandBufferAsync_Internal" => {
            if a.len() == 3 && !(0..=2).contains(&a[2].as_i32()?) {
                return Err(host("invalid compute queue"));
            }
            commandbuffer::execute(e, vm, &a[1])?;
        }
        "Submit_Internal" => {
            let commands = {
                let mut g = e.gfx()?;
                if g.srp.pass.is_some() {
                    return Err(host("render pass open at Submit"));
                }
                std::mem::take(&mut g.srp.draws)
            };
            let cameras: BTreeSet<i32> = commands.sky.iter().chain(commands.order.keys()).copied().collect();
            let mut post = Vec::new();
            for camera in cameras {
                if let Some(p) = static_world::volumes::universal::capture(e, vm, camera).map_err(anyhow_err)? {
                    post.push((camera, p));
                }
            }
            let mut g = e.gfx()?;
            let p = &mut g.srp;
            p.submitted.post.extend(post);
            p.submitted.sky.extend(commands.sky);
            for (cam, drawn) in commands.modes {
                let all = p.submitted.modes.entry(cam).or_default();
                for (id, modes) in drawn {
                    all.entry(id).or_default().extend(modes);
                }
            }
            for (cam, lights) in commands.lights {
                p.submitted.lights.entry(cam).or_default().extend(lights);
            }
            for (cam, items) in commands.order {
                p.submitted.order.entry(cam).or_default().extend(items);
            }
        }
        "DrawShadows_Internal" => {
            let key = member(vm, &a[1], "_cullResults")?.as_native_int()?;
            let ix = member(vm, &a[1], "lightIndex")?.as_i32()? as usize;
            draw_shadows(e, vm, key, ix)?;
        }
        _ => {
            let cam = e.world()?.id(&a[1])?;
            camera_operation(e, vm, name, cam, a.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0)?;
        }
    }
    Ok(None)
}
/// Draw the shadow casters of light `ix` with the matrices last selected
/// for it into the bound shadow map.
pub(super) fn draw_shadows(e: &Engine, vm: &mut Runtime, key: isize, ix: usize) -> R<()> {
    shadow_list(e,vm,key,ix,None)
}
fn shadow_list(e:&Engine,vm:&mut Runtime,key:isize,ix:usize,job:Option<prepare::Preparation>)->R<()> {
    if e.gfx()?.srp.output != targets::Output::Unset {
        return Ok(());
    }
    {
            let g = e.gfx()?;
            let c = g.srp.get(key)?;
            let (_, _, vp, sphere) = g
                .srp
                .shadow
                .filter(|(k, i, _, _)| *k == key && *i == ix)
                .ok_or_else(|| host("SRP shadow matrices not selected"))?;
            let target = g
                .active_render_texture
                .ok_or_else(|| host("no shadow map bound"))?;
            let filter = prepare::Filter::Shadow(ix);
            let selected = match job {
                Some(work) => work.submitted(&c.objects,&filter)?,
                None => filter.select(&c.objects).into(),
            };
            let ids = selected.iter().map(|&i| &c.objects[i])
                .filter(|o| o.center.distance(sphere.truncate()) <= sphere.w + o.extents.length())
                .map(|o| (o.id, State::default()))
                .collect::<Vec<_>>();
            drop(g);
            draw_mesh(e, vm, target, vp, &ids, 0, true)?;
    }
    Ok(())
}
/// Camera-scoped context operations shared by the 2018 immediate calls and
/// the 2019 commands replayed at Submit.
pub(super) fn camera_operation(e: &Engine, vm: &mut Runtime, name: &str, cam: i32, stereo: bool) -> R<()> {
    {
        {
            let v = camera::view(e, cam)?;
            let mut g = e.gfx()?;
            match name {
                "SetupCameraProperties_Internal" => {
                    g.gl.model_view = v.world_to_camera;
                    g.gl.projection = v.projection;
                    g.gl.viewport = v.pixel;
                    g.srp.camera = Some(cam);
                    if stereo {
                        g.srp.stereo = Some(cam)
                    }
                }
                "DrawSkybox_Internal" => {
                    g.srp.draws.sky.insert(cam);
                }
                "StartMultiEye_Internal" => {
                    if g.srp.stereo.is_some_and(|id| id != cam) {
                        return Err(host("different stereo camera active"));
                    }
                    g.srp.stereo = Some(cam);
                    g.gl.model_view = v.world_to_camera;
                    g.gl.projection = v.projection;
                }
                "StopMultiEye_Internal" => {
                    if g.srp.stereo != Some(cam) {
                        return Err(host("stereo camera mismatch"));
                    }
                    g.srp.stereo = None;
                }
                "StereoEndRender_Internal" => {
                    if g.srp.stereo.is_some_and(|id| id != cam) {
                        return Err(host("stereo resolve mismatch"));
                    }
                    g.srp.stereo = None;
                    drop(g);
                    camera::render_target(e, vm, cam)?;
                }
                _ => return Err(host("unknown SRP camera operation")),
            }
        }
    }
    Ok(())
}
fn camera_count(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    validate(e, member(vm, &a[0], "m_Ptr")?.as_native_int()?)?;
    Ok(Some(Value::I32(e.gfx()?.srp.cameras_2019.len() as i32)))
}
fn camera_at(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    validate(e, member(vm, &a[0], "m_Ptr")?.as_native_int()?)?;
    let index = a[1].as_i32()?;
    let id = e.gfx()?.srp.cameras_2019.get(index as usize).copied();
    if let Some(id) = id {
        Ok(Some(e.world()?.wrapper(id)?))
    } else {
        // Retail 0x72f14d formats and reports the index, then returns
        // a null object (distinct from using an expired context).
        e.warn(format!("Index {index} is out of bounds"));
        Ok(Some(Value::Null))
    }
}
/// 2019 manager pulls the host camera snapshot through its context
/// object. Exact retail KKS wrappers 0x96a380/0x96a3b0 dereference m_Ptr,
/// then index/count its active render-loop camera array.
pub(super) fn install_2019_frontend(vm: &mut Runtime, e: &Shared) {
    const CTX_2019: &str = "UnityEngine.Rendering.ScriptableRenderContext";
    on(vm, e, CTX_2019, &["GetNumberOfCameras_Internal_Injected"], 1, true, camera_count);
    on(vm, e, CTX_2019, &["GetCamera_Internal_Injected"], 2, true, camera_at);
    // Retail RVA 0x96a150 validates the camera object and its cached
    // native pointer, then calls a bare return at 0x0868e0. Editor
    // gizmos are not drawn by this installed player. Neither the
    // context token nor subset is otherwise used by this retail route.
    on(vm, e, CTX_2019, &["DrawGizmos_Internal_Injected"], 3, true, |e, _, a| {
        if e.world()?.try_id(&a[1]).is_none() {
            return Err(crate::native::world::null_reference());
        }
        Ok(None)
    });
    // Native 2019 command op 2/3 deep-copies the input command buffer
    // (72bc90/72bd90 -> 6d1be0), op 4 configures a mono camera, and op 5
    // requests a skybox. Submit owns execution, not the enqueue call.
    on(vm, e, CTX_2019, &["ExecuteCommandBuffer_Internal_Injected"], 2, true,
        |e, vm, a| buffer_2019(e, vm, a, false));
    on(vm, e, CTX_2019, &["ExecuteCommandBufferAsync_Internal_Injected"], 3, true,
        |e, vm, a| buffer_2019(e, vm, a, true));
    let setup_args = if e.unity_version.starts_with("2019.1.") { 3 } else { 4 };
    on(vm, e, CTX_2019, &["SetupCameraProperties_Internal_Injected"], setup_args, true,
        |e, vm, a| {
            valid_2019(e, vm, &a[0])?;
            let cam = camera_id(e, &a[1])?;
            if a[2].as_i32()? != 0 {
                return Err(host("2019 SRP stereo camera setup requires an XR backend"));
            }
            e.gfx()?.srp.pending_2019.push(Queued2019::Camera(cam));
            Ok(None)
        });
    on(vm, e, CTX_2019, &["DrawSkybox_Internal_Injected"], 2, true,
        |e, vm, a| {
            valid_2019(e, vm, &a[0])?;
            let cam = camera_id(e, &a[1])?;
            e.gfx()?.srp.pending_2019.push(Queued2019::Skybox(cam));
            Ok(None)
        });
    on(vm, e, CTX_2019, &["Submit_Internal_Injected"], 1, true,
        |e, vm, a| submit_2019(e, vm, a));
}

pub(super) enum Queued2019 {
    Buffer(Vec<commandbuffer::Command>),
    Camera(i32),
    Skybox(i32),
    Draw(DrawRequest),
    ListDraw(DrawRequest, prepare::Preparation),
    ListShadows(isize, usize, prepare::Preparation),
    Shadows(isize, usize),
    BeginPass([i32; 3], Vec<Attachment>, Option<usize>),
    SubPass(Vec<i32>, Vec<i32>, bool),
    EndSubPass,
    EndPass,
    Stereo(&'static str, i32),
    RenderObject,
}

pub(super) fn valid_2019(e: &Engine, vm: &Runtime, this: &Value) -> R<()> {
    validate(e, member(vm, this, "m_Ptr")?.as_native_int()?)
}

pub(super) fn camera_id(e: &Engine, value: &Value) -> R<i32> {
    let world = e.world()?;
    let id = world.try_id(value).ok_or_else(crate::native::world::null_reference)?;
    if world.obj(id)?.class != camera::CLASS_CAMERA {
        return Err(host("expected SRP Camera"));
    }
    Ok(id)
}

fn buffer_2019(e: &Engine, vm: &mut Runtime, a: &[Value], asynchronous: bool) -> R<Option<Value>> {
    valid_2019(e, vm, &a[0])?;
    if asynchronous && !(0..=2).contains(&a[2].as_i32()?) {
        return Err(host("invalid compute queue"));
    }
    let snapshot = commandbuffer::snapshot(e, vm, &a[1])?;
    e.gfx()?.srp.pending_2019.push(Queued2019::Buffer(snapshot));
    Ok(None)
}

fn submit_2019(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    valid_2019(e, vm, &a[0])?;
    let commands = {
        let mut g = e.gfx()?;
        if g.srp.pass.is_some() {
            return Err(host("render pass open at Submit"));
        }
        std::mem::take(&mut g.srp.pending_2019)
    };
    for command in commands {
        replay(e, vm, command)?;
    }
    let result = call(e, vm, a, "Submit_Internal");
    rendertexture::finish_submission(e, vm)?;
    result
}

pub(super) fn replay(e: &Engine, vm: &mut Runtime, command: Queued2019) -> R<()> {
    match command {
        Queued2019::Buffer(snapshot) => commandbuffer::execute_snapshot(e, vm, snapshot)?,
        Queued2019::Camera(cam) => {
            let v = camera::view(e, cam)?;
            let mut g = e.gfx()?;
            g.gl.model_view = v.world_to_camera;
            g.gl.projection = v.projection;
            g.gl.viewport = v.pixel;
            g.srp.camera = Some(cam);
            if g.srp.output != targets::Output::Unset {
                g.srp.output = targets::Output::Scene;
            }
        }
        Queued2019::Skybox(cam) => {
            if e.world()?.objects.contains_key(&cam) {
                e.gfx()?.srp.draws.sky.insert(cam);
            }
        }
        Queued2019::Draw(request) => execute_draw(e, vm, request)?,
        Queued2019::ListDraw(request, job) => draw_prepared(e,vm, request, Some(job))?,
        Queued2019::ListShadows(key, light, job) => shadow_list(e, vm, key, light, Some(job))?,
        Queued2019::Shadows(key, light) => draw_shadows(e, vm, key, light)?,
        Queued2019::BeginPass(size, attachments, depth) => begin_indexed(e, size, attachments, depth)?,
        Queued2019::SubPass(colors, inputs, read_only) => subpass_indexed(e, &colors, &inputs, read_only)?,
        // 72BC70: closing a subpass keeps the pass and its targets.
        Queued2019::EndSubPass => {
            if e.gfx()?.srp.pass.is_none() {
                return Err(host("EndSubPass without render pass"));
            }
        }
        Queued2019::EndPass => end_pass(e)?,
        Queued2019::Stereo(name, cam) => camera_operation(e, vm, name, cam, false)?,
        Queued2019::RenderObject => {
            for id in crate::native::lifecycle::receivers(e, vm, "OnRenderObject")? {
                if crate::native::lifecycle::receives(e, id)? {
                    crate::native::lifecycle::send(e, vm, id, "OnRenderObject")?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, n) in [
        ("SetupCameraProperties_Internal", 2),
        ("DrawShadows_Internal", 1),
        ("ExecuteCommandBuffer_Internal", 1),
        ("ExecuteCommandBufferAsync_Internal", 2),
        ("Submit_Internal", 0),
        ("DrawSkybox_Internal", 1),
        ("StartMultiEye_Internal", 1),
        ("StopMultiEye_Internal", 1),
        ("StereoEndRender_Internal", 1),
    ] {
        on(vm, e, CTX, &[name], n, false, move |e, vm, a| {
            call(e, vm, a, name)
        });
        // 2018.3 passes the context struct as an explicit first argument.
        on(vm, e, CTX, &[&format!("{name}_Injected")], n + 1, true, move |e, vm, a| {
            let mut a = a.to_vec();
            if name == "DrawShadows_Internal" {
                a[1] = crate::native::math::deref(vm, &a[1])?;
            }
            call(e, vm, &a, name)
        });
    }
    for (name, n) in [
        ("INTERNAL_CALL_DrawRenderers_Internal", 4),
        ("INTERNAL_CALL_DrawRenderers_StateBlock_Internal", 5),
        ("INTERNAL_CALL_DrawRenderers_StateMap_Internal", 6),
        ("DrawRenderers_Internal_Injected", 4),
        ("DrawRenderers_StateBlock_Internal_Injected", 5),
        ("DrawRenderers_StateMap_Internal_Injected", 6),
    ] {
        on(vm, e, CTX, &[name], n, true, draws)
    }
    on(vm, e, CTX, &["GetNumberOfCameras_Internal_Injected"], 1, true, camera_count);
    on(vm, e, CTX, &["GetCamera_Internal_Injected"], 2, true, camera_at);
    on(vm, e, CTX, &["BeginRenderPassInternal"], 6, true, begin);
    on(vm, e, CTX, &["BeginSubPassInternal"], 4, true, subpass);
    on(vm, e, CTX, &["EndRenderPassInternal"], 1, true, end);
}
#[test]
#[ignore = "UnityEngine.CoreModule 2018.2"]
fn render_target_pixels_and_depth_rejection() -> anyhow::Result<()> {
    use crate::native::{
        bind,
        gfx::{MeshData, SubMesh},
        session,
    };
    let path = std::path::PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(path.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Test", "Test.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "triangle", false)?;
    let ty = e.managed_type(&vm, "UnityEngine.MeshFilter")?;
    let filter = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let ty = e.managed_type(&vm, "UnityEngine.MeshRenderer")?;
    let rid = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let mo = vm.new_object(&e.managed_type(&vm, "UnityEngine.Mesh")?)?;
    let mid = material::new_asset(&e, &mut vm, mo, 43, "tri", Default::default())?;
    props::set_object(&e, filter, "m_Mesh", &Value::Object(mo))?;
    let mut mesh = MeshData::default();
    for z in [-0.5, 0.5] {
        mesh.positions.extend([
            Vec3::new(-1., -1., z),
            Vec3::new(1., -1., z),
            Vec3::new(0., 1., z),
        ]);
        mesh.colors.extend(
            [if z < 0. {
                [1., 0., 0., 1.]
            } else {
                [0., 1., 0., 1.]
            }; 3],
        );
    }
    mesh.submeshes.push(SubMesh {
        indices: vec![0, 1, 2, 3, 4, 5],
        ..Default::default()
    });
    e.gfx()?.store_mesh(mid, mesh);
    let t = Value::Object(vm.new_object(&e.managed_type(&vm, "UnityEngine.Texture2D")?)?);
    let dst = material::create_texture(&e, &mut vm, &t, 8, 8, 4)?;
    let center = 4 * (4 * 8 + 4);
    for (write, expected) in [(true, [255, 0, 0, 255]), (false, [0, 255, 0, 255])] {
        draw_mesh(
            &e,
            &mut vm,
            dst,
            Mat4::IDENTITY,
            &[(
                rid,
                State {
                    write,
                    ..State::default()
                },
            )],
            0,
            false,
        )?;
        let image = material::cpu_pixels(&e, dst)?;
        assert_eq!(image.rgba[center..center + 4], expected);
    }
    draw_mesh(
        &e,
        &mut vm,
        dst,
        Mat4::IDENTITY,
        &[(rid, State::default())],
        0,
        true,
    )?;
    let image = material::cpu_pixels(&e, dst)?;
    assert_eq!(image.rgba[center..center + 4], [64, 64, 64, 255]);
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires the original KKS Unity 2019 managed framework"]
fn installed_kks_2019_srp_submits_camera_sky_and_command_snapshots() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let version = std::env::var("SRP_TEST_VERSION").unwrap_or_else(|_| "2019.4.9f1".into());
    let e = session::empty_engine(&version, [640, 480]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("SRPCameraProbe", "SRPCameraProbe.unity", 0);
    e.world()?.active_scene = scene;
    let camera_type = e.managed_type(&vm, "UnityEngine.Camera")?;
    let go = bind::core::create_game_object(&e, &mut vm, None, "camera", false)?;
    let camera = bind::core::add_component(&e, &mut vm, go, &camera_type)?;
    let camera_object = e.world()?.wrapper(camera)?;
    props::update_fields(&e, camera, |f| {
        props::set_field(f, "field of view", crate::managed::Value::Float(47.));
    })?;
    let ctx_name = "UnityEngine.Rendering.ScriptableRenderContext";
    let ctx_type = e.managed_type(&vm, ctx_name)?;
    let ctx = named(&e, &mut vm, ctx_name, &[("m_Ptr", Value::NativeInt(17))])?;
    let ctx_object = vm.box_value(ctx, &ctx_type)?.as_object()?;
    let _context_root = vm.root(ctx_object)?;
    let byref = Value::ByRef(ManagedByRef::Boxed(ctx_object));
    let ctx = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<Option<Value>> {
        let method = vm.find_method(core, ctx_name, name, args.len())?;
        let mut call = vec![byref.clone()];
        call.extend_from_slice(args);
        Ok(vm.invoke(method, &call)?)
    };
    {
        let mut g = e.gfx()?;
        g.srp.epoch = 17;
        g.srp.running = true;
        g.srp.cameras_2019.push(camera);
    }
    let cb_name = "UnityEngine.Rendering.CommandBuffer";
    let buf = vm.new_object(&e.managed_type(&vm, cb_name)?)?;
    let _buf_root = vm.root(buf)?;
    let buf = Value::Object(buf);
    let cb = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<Option<Value>> {
        let method = if name == "SetGlobalFloat" {
            let ty = vm.find_type(core, cb_name)?;
            let sig = [vm.builtin("System.Int32"), vm.builtin("System.Single")];
            vm.find_method_by_signature(&ty, name, &sig)?
        } else {
            vm.find_method(core, cb_name, name, args.len())?
        };
        let mut call = vec![buf.clone()];
        call.extend_from_slice(args);
        Ok(vm.invoke(method, &call)?)
    };
    cb(&mut vm, ".ctor", &[])?;
    let field = "_CrySirror2019Queue";
    let property = e.gfx()?.property_id(field);
    cb(&mut vm, "SetGlobalFloat", &[Value::I32(property), Value::F32(3.25)])?;
    ctx(&mut vm, "ExecuteCommandBuffer", std::slice::from_ref(&buf))?;
    cb(&mut vm, "Clear", &[])?;
    cb(&mut vm, "SetGlobalFloat", &[Value::I32(property), Value::F32(5.25)])?;
    let argc = if version.starts_with("2019.1.") { 2 } else { 3 };
    let setup = vm.find_method(core, ctx_name, "SetupCameraProperties", argc)?;
    let args = [byref.clone(), camera_object.clone(), Value::I32(0), Value::I32(2)];
    vm.invoke(setup, &args[..=argc])?;
    ctx(&mut vm, "DrawSkybox", std::slice::from_ref(&camera_object))?;
    {
        let g = e.gfx()?;
        assert_eq!(g.srp.pending_2019.len(), 3);
        assert!(!g.global_floats.contains_key(field));
        assert_eq!(g.srp.camera, None);
        assert!(g.srp.submitted.sky.is_empty());
    }
    ctx(&mut vm, "Submit", &[])?;
    let v = camera::view(&e, camera)?;
    {
        let g = e.gfx()?;
        assert_eq!(g.global_floats.get(field), Some(&3.25));
        assert_eq!(g.srp.camera, Some(camera));
        assert_eq!(g.srp.submitted.sky, BTreeSet::from([camera]));
        assert_eq!(g.gl.projection, v.projection);
        assert_eq!(g.gl.model_view, v.world_to_camera);
        assert_eq!(g.gl.viewport, v.pixel);
        assert!(g.srp.pending_2019.is_empty());
    }
    ctx(&mut vm, "ExecuteCommandBufferAsync", &[buf.clone(), Value::I32(1)])?;
    cb(&mut vm, "Clear", &[])?;
    ctx(&mut vm, "Submit", &[])?;
    assert_eq!(e.gfx()?.global_floats.get(field), Some(&5.25));
    assert!(ctx(&mut vm, "DrawSkybox", &[Value::Null]).unwrap_err().to_string().contains("NullReferenceException"));
    e.gfx()?.srp.running = false;
    assert!(ctx(&mut vm, "DrawSkybox", &[camera_object]).unwrap_err().to_string().contains("expired ScriptableRenderContext"));
    Ok(())
}
