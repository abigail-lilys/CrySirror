// SPDX-License-Identifier: MPL-2.0
//! An updated Cubism 4 model as an engine [`PuppetFrame`], drawn as the
//! shipped framework's WebGL renderer draws it:
//! - drawables in render order, only those visible (valid, opacity ≠ 0);
//! - texture coordinates as stored (the renderer's `1 − v` undoes its
//!   unflipped texture upload);
//! - blend normal, additive or multiplicative, and from 5.3 the shader
//!   blends of the packed colour and alpha modes; premultiplied blending in
//!   stored (gamma) channels with continuous mask coverage;
//! - 5.3 offscreens as frame layers: an offscreen opens at its render order,
//!   and an object outside its owner part closes it, as the renderer's
//!   `submitDrawToParentOffscreen` does; the layer composites as a quad over
//!   the whole target at the offscreen's opacity, multiply colour, blend
//!   mode and masks (its inverted-mask bit as a drawable's);
//! - masks drawn from their drawables' geometry and texture alpha at full
//!   opacity with normal blending, whenever the mask drawable is valid, and
//!   inverted when the drawable's inverted-mask bit is set; a drawable whose
//!   masks are all invalid has an empty mask (hidden, or unmasked when
//!   inverted);
//! - 4.02+ multiply and screen colours apply to the texture colour (vertex
//!   colours: multiplied, then screened);
//! - single-sided drawables lose the triangles GL would cull: the renderer
//!   enables culling with counter-clockwise front faces and the context's
//!   cull face (back by default), decided on the model-space triangle by
//!   the caller, who knows the transform to the window.
use crate::cubism4::{ALPHA_DISJOINT_OVER, BlendMode, COLOR_ADD_COMPATIBLE, COLOR_COLOR, COLOR_MULTIPLY_COMPATIBLE, COLOR_NORMAL, Model};
use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};

/// Which faces a culled (single-sided) drawable drops, for a model-space
/// triangle: true keeps it.
pub type Keep<'a> = dyn Fn([[f32; 2]; 3]) -> bool + 'a;

/// Counter-clockwise in the model's y-up space.
pub fn counter_clockwise(t: [[f32; 2]; 3]) -> bool {
    (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]) > 0.
}

/// The model on its own canvas (pixels, y down), back faces culled as with
/// an unmirrored transform.
pub fn frame(model: &Model, textures: &[String]) -> PuppetFrame {
    let c = model.moc().canvas.clone();
    let to_pixels = |x: f32, y: f32| -> [f32; 2] {
        let py = if c.reverse_y { c.origin[1] + y * c.pixels_per_unit } else { c.origin[1] - y * c.pixels_per_unit };
        [x * c.pixels_per_unit + c.origin[0], py]
    };
    // With the canvas reversed the core reports y down: mirror the test.
    let keep = |t: [[f32; 2]; 3]| counter_clockwise(t) != c.reverse_y;
    frame_mapped(model, textures, c.size, &to_pixels, &keep, &keep)
}

/// The model in a frame of `size`, its model-space positions (as the core
/// reports them) mapped by `map`; `keep` and `keep_mask` filter the
/// single-sided triangles of drawn meshes and of masks (the renderer draws
/// masks through their own matrix).
pub fn frame_mapped(model: &Model, textures: &[String], size: [f32; 2], map: &dyn Fn(f32, f32) -> [f32; 2], keep: &Keep, keep_mask: &Keep) -> PuppetFrame {
    let moc = model.moc();
    let a = &moc.meshes;
    let part = |i: usize, mask: bool| -> FramePart {
        let d = &model.drawables[i];
        let n = a.vertex_count[i] as usize;
        let uv0 = a.uv_begin[i] as usize;
        let ib = a.index_begin[i] as usize;
        let pos: Vec<[f32; 2]> = d.positions.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
        let cull = a.flags[i] & 4 == 0;
        let mut indices = Vec::with_capacity(a.index_count[i] as usize);
        for t in moc.position_indices[ib..ib + a.index_count[i] as usize].chunks_exact(3) {
            let t = [t[0] as u16 as u32, t[1] as u16 as u32, t[2] as u16 as u32];
            let filter: &Keep = if mask { keep_mask } else { keep };
            if cull && !filter([pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]]) {
                continue;
            }
            indices.extend(t);
        }
        let opacity = if mask { 1. } else { d.opacity };
        let [r, g, b] = if mask { [1.; 3] } else { d.multiply_color };
        FramePart {
            id: if mask { format!("{}#mask", a.ids[i]) } else { a.ids[i].clone() },
            texture: a.texture[i],
            positions: pos.iter().map(|p| map(p[0], p[1])).collect(),
            uvs: (0..n).map(|k| [moc.uvs[uv0 + k * 2], moc.uvs[uv0 + k * 2 + 1]]).collect(),
            indices,
            colors: vec![[r, g, b, opacity]; n],
            screen: if mask { Vec::new() } else { screen_colors(d.screen_color, n) },
            blend: if mask { PartBlend::Normal } else { part_blend(model.drawables[i].blend) },
            masks: Vec::new(),
            alpha_transfer: None,
            invert_mask: false,
            visible: !mask,
        }
    };
    let new_frame = || PuppetFrame { stored_rgb: true, coverage_masks: true, size, textures: textures.to_vec(), ..Default::default() };
    // Drawables and (5.3) offscreens in render order.
    let o = &moc.extensions.offscreens;
    let mut objects: Vec<(i32, Object)> = (0..model.drawables.len())
        .filter(|&i| model.drawables[i].visible())
        .map(|i| (model.drawables[i].render_order, Object::Drawable(i)))
        .chain((0..model.offscreens.len()).map(|s| (model.offscreens[s].render_order, Object::Offscreen(s))))
        .collect();
    objects.sort_by_key(|o| o.0);
    // Open layers: the frame being drawn, its offscreen and its masks.
    let mut stack: Vec<Open> = vec![Open { frame: new_frame(), offscreen: None, mask_part: Default::default() }];
    let parents = &moc.parts.parent;
    let under = |mut part: i32, owner: i32| {
        while part != -1 {
            if part == owner {
                return true;
            }
            part = parents[part as usize];
        }
        false
    };
    // The renderer's offscreen tree: an object outside the open offscreen's
    // part closes it (`submitDrawToParentOffscreen`).
    let close_until = |stack: &mut Vec<Open>, parent_part: i32| {
        while let Some(s) = stack.last().and_then(|l| l.offscreen) {
            if under(parent_part, o.owner[s]) {
                break;
            }
            let layer = stack.pop().unwrap();
            let host = stack.last_mut().unwrap();
            composite(model, host, layer, size, &part);
        }
    };
    for (_, object) in objects {
        match object {
            Object::Offscreen(s) => {
                close_until(&mut stack, parents[o.owner[s] as usize]);
                stack.push(Open { frame: new_frame(), offscreen: Some(s), mask_part: Default::default() });
            }
            Object::Drawable(i) => {
                close_until(&mut stack, a.parent_part[i]);
                let open = stack.last_mut().unwrap();
                let begin = a.mask_begin[i] as usize;
                let masks = mask_parts(model, open, &moc.drawable_masks[begin..begin + a.mask_count[i] as usize], &part);
                let inverted = a.flags[i] & 8 != 0;
                if a.mask_count[i] > 0 && masks.is_empty() && !inverted {
                    continue;
                }
                let mut p = part(i, false);
                if p.indices.is_empty() {
                    continue;
                }
                p.invert_mask = inverted && !masks.is_empty();
                p.masks = masks;
                open.frame.parts.push(p);
            }
        }
    }
    close_until(&mut stack, -1);
    let mut frame = stack.pop().unwrap().frame;
    degenerate_empty(&mut frame);
    frame
}

enum Object {
    Drawable(usize),
    Offscreen(usize),
}

/// A frame being built: the model's, or an offscreen layer's.
struct Open {
    frame: PuppetFrame,
    offscreen: Option<usize>,
    /// Drawable → its mask part in this frame.
    mask_part: std::collections::HashMap<usize, usize>,
}

/// The parts drawing `masks` (drawable indices) in `open`, skipping invalid
/// drawables, each added once as an invisible part.
fn mask_parts(model: &Model, open: &mut Open, masks: &[i32], part: &dyn Fn(usize, bool) -> FramePart) -> Vec<usize> {
    let mut out = Vec::new();
    for &m in masks {
        let m = m as usize;
        if !model.drawables[m].valid {
            continue;
        }
        let parts = &mut open.frame.parts;
        let at = *open.mask_part.entry(m).or_insert_with(|| {
            parts.push(part(m, true));
            parts.len() - 1
        });
        out.push(at);
    }
    out
}

/// A packed Cubism blend mode as a frame blend: normal/over and the two
/// pre-5.3 modes blend in fixed function, the rest in the shader.
pub fn part_blend(packed: u32) -> PartBlend {
    let BlendMode { color, alpha } = BlendMode::unpack(packed);
    match (color, alpha) {
        (COLOR_NORMAL, 0) => PartBlend::Normal,
        (COLOR_ADD_COMPATIBLE, _) => PartBlend::Add,
        (COLOR_MULTIPLY_COMPATIBLE, _) => PartBlend::Multiply,
        (c, a) if c <= COLOR_COLOR && a <= ALPHA_DISJOINT_OVER => PartBlend::Cubism { color: c as u8, alpha: a as u8 },
        // Unknown modes draw as normal, as the framework's fallback shader.
        _ => PartBlend::Normal,
    }
}

/// Closes `layer` into `host`: a quad over the whole target (the
/// framework's offscreen spans its render target) textured by the layer, at
/// the offscreen's opacity, multiply colour, blend mode and masks.
fn composite(model: &Model, host: &mut Open, layer: Open, size: [f32; 2], part: &dyn Fn(usize, bool) -> FramePart) {
    let s = layer.offscreen.expect("an offscreen layer");
    let moc = model.moc();
    let o = &moc.extensions.offscreens;
    let state = &model.offscreens[s];
    let owner = o.owner[s] as usize;
    if !model.part_valid[owner] || state.opacity == 0. || layer.frame.parts.iter().all(|p| !p.visible) {
        return;
    }
    let begin = o.mask_begin[s] as usize;
    let masks = mask_parts(model, host, &moc.drawable_masks[begin..begin + o.mask_count[s] as usize], part);
    let inverted = o.flags[s] & 8 != 0;
    if o.mask_count[s] > 0 && masks.is_empty() && !inverted {
        return;
    }
    let mut frame = layer.frame;
    degenerate_empty(&mut frame);
    let index = host.frame.textures.len() + host.frame.layers.len();
    host.frame.layers.push(frame);
    let [w, h] = size;
    let [r, g, b] = state.multiply_color;
    host.frame.parts.push(FramePart {
        id: format!("{}#offscreen", moc.parts.ids[owner]),
        texture: index as u32,
        positions: vec![[-w, -h], [2. * w, -h], [2. * w, 2. * h], [-w, 2. * h]],
        uvs: vec![[0.; 2]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        colors: vec![[r, g, b, state.opacity]; 4],
        blend: part_blend(o.blend[s]),
        screen: screen_colors(state.screen_color, 4),
        alpha_transfer: None,
        invert_mask: inverted && !masks.is_empty(),
        masks,
        visible: true,
    });
}

/// Per-vertex screen colours; none when black (the identity).
fn screen_colors(screen: [f32; 3], n: usize) -> Vec<[f32; 3]> {
    if screen == [0.; 3] { Vec::new() } else { vec![screen; n] }
}

/// A mask whose triangles were all culled draws nothing; frames require
/// triangles, so it keeps a degenerate one.
fn degenerate_empty(frame: &mut PuppetFrame) {
    for p in &mut frame.parts {
        if p.indices.is_empty() {
            p.indices = vec![0, 0, 0];
        }
    }
}

/// An updated Cubism 2 model as a [`PuppetFrame`], drawn as the 2.1 core's
/// WebGL renderer draws it: meshes in draw order that are available and in
/// range, at their opacity × part opacity × deformer opacity and skipped
/// below 0.01; normal, additive or multiplicative blending; clip masks from
/// the `clip_ids` meshes' texture alpha (drawn while in range, at full
/// opacity); texture coordinates as stored (the core's `1 − v` and the
/// flipped texture upload cancel). Positions are canvas pixels mapped by
/// `map`; `keep` and `keep_mask` filter the triangles of culled meshes
/// (the core draws with clockwise front faces, masks counter-clockwise).
pub fn frame2_mapped(model: &crate::cubism2::Model2, textures: &[String], size: [f32; 2], map: &dyn Fn(f32, f32) -> [f32; 2], keep: &Keep, keep_mask: &Keep) -> PuppetFrame {
    let moc = model.moc().clone();
    let mesh = |i: usize| -> &crate::moc2::Mesh {
        let (p, j) = model.mesh_refs[i];
        &moc.parts[p].meshes[j]
    };
    let part = |i: usize, mask: bool, opacity: f32| -> Option<FramePart> {
        let m = mesh(i);
        let s = &model.meshes[i];
        let pos: Vec<[f32; 2]> = s.positions().chunks_exact(2).map(|p| [p[0], p[1]]).collect();
        if pos.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
            return None;
        }
        let filter: &Keep = if mask { keep_mask } else { keep };
        let mut indices = Vec::with_capacity(m.indices.len());
        for t in m.indices.chunks_exact(3) {
            let t = [t[0] as u32, t[1] as u32, t[2] as u32];
            if m.culling && !filter([pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]]) {
                continue;
            }
            indices.extend(t);
        }
        let n = pos.len();
        Some(FramePart {
            id: if mask { format!("{}#mask", m.id) } else { m.id.clone() },
            texture: m.texture.max(0) as u32,
            positions: pos.iter().map(|p| map(p[0], p[1])).collect(),
            uvs: (0..n).map(|k| [m.uvs[k * 2], m.uvs[k * 2 + 1]]).collect(),
            indices,
            colors: vec![[1., 1., 1., opacity]; n],
            blend: match (mask, m.blend) {
                (false, 1) => PartBlend::Add,
                (false, 2) => PartBlend::Multiply,
                _ => PartBlend::Normal,
            },
            masks: Vec::new(),
            screen: Vec::new(),
            alpha_transfer: None,
            invert_mask: false,
            visible: !mask,
        })
    };
    let ids: std::collections::HashMap<&str, usize> = (0..model.meshes.len()).map(|i| (mesh(i).id.as_str(), i)).collect();
    let mut parts: Vec<FramePart> = Vec::new();
    let mut mask_part = std::collections::HashMap::new();
    for &i in &model.draw_list {
        let s = &model.meshes[i];
        if !s.available || s.out_of_range {
            continue;
        }
        let (p, _) = model.mesh_refs[i];
        let opacity = s.opacity * model.part_opacity[p] * s.base_opacity;
        if !(opacity >= 0.01) {
            continue;
        }
        let mut masks = Vec::new();
        for id in &mesh(i).clip_ids {
            let Some(&m) = ids.get(id.as_str()) else { continue };
            if model.meshes[m].out_of_range {
                continue;
            }
            let at = match mask_part.get(&m) {
                Some(&at) => at,
                None => {
                    let Some(mp) = part(m, true, 1.) else { continue };
                    parts.push(mp);
                    mask_part.insert(m, parts.len() - 1);
                    parts.len() - 1
                }
            };
            masks.push(at);
        }
        let Some(mut fp) = part(i, false, opacity as f32) else { continue };
        if fp.indices.is_empty() {
            continue;
        }
        fp.masks = masks;
        parts.push(fp);
    }
    for p in &mut parts {
        if p.indices.is_empty() {
            p.indices = vec![0, 0, 0];
        }
    }
    PuppetFrame { layers: Vec::new(), stored_rgb: true, coverage_masks: true, size, parts, textures: textures.to_vec() }
}

/// A Cubism 2 model on its own canvas (pixels, y down), presented upright:
/// the core's clockwise front faces in window space are counter-clockwise
/// in the canvas's y-down numbers, as are the masks' front faces.
pub fn frame2(model: &crate::cubism2::Model2, textures: &[String]) -> PuppetFrame {
    let size = [model.moc().canvas_width as f32, model.moc().canvas_height as f32];
    let keep = |t: [[f32; 2]; 3]| counter_clockwise(t);
    frame2_mapped(model, textures, size, &|x, y| [x, y], &keep, &keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_blends_pick_fixed_function_or_shader_composites() {
        assert_eq!(part_blend(0), PartBlend::Normal);
        assert_eq!(part_blend(1), PartBlend::Add);
        assert_eq!(part_blend(2 | 3 << 8), PartBlend::Multiply);
        assert_eq!(part_blend(0x106), PartBlend::Cubism { color: 6, alpha: 1 });
        assert_eq!(part_blend(0x400), PartBlend::Cubism { color: 0, alpha: 4 });
        assert_eq!(part_blend(17), PartBlend::Cubism { color: 17, alpha: 0 });
        assert_eq!(part_blend(18), PartBlend::Normal);
        assert_eq!(part_blend(0x500), PartBlend::Normal);
    }

    /// Ren (Cubism 5.3) of a local CubismWebSamples checkout (Live2D Free
    /// Material License: used locally, never committed).
    #[test]
    #[ignore = "requires local/reference/CubismWebSamples (sample models are not distributed)"]
    fn offscreens_become_nested_layers() {
        let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../local/reference/CubismWebSamples/Samples/Resources/Ren"));
        let user = crate::user_model::UserModel::load(&std::fs::read(dir.join("Ren.model3.json")).unwrap(), &mut |p: &str| Ok(std::fs::read(dir.join(p))?)).unwrap();
        let mut model = user.model.core;
        model.update();
        let f = frame(&model, &user.textures);
        f.validate().unwrap();
        // PartAll's offscreen holds the whole model.
        let composites: Vec<&FramePart> = f.parts.iter().filter(|p| p.texture as usize >= f.textures.len()).collect();
        assert_eq!((f.layers.len(), composites.len()), (1, 1));
        assert_eq!(composites[0].id, "PartAll#offscreen");
        fn count(f: &PuppetFrame) -> (usize, usize) {
            f.layers.iter().map(count).fold((f.layers.len(), f.parts.iter().filter(|p| p.visible && p.texture as usize >= f.textures.len()).count()), |a, b| (a.0 + b.0, a.1 + b.1))
        }
        let (layers, drawn) = count(&f);
        assert_eq!(layers, drawn);
        // Offscreens with content at the default pose (PartDisplay and its
        // children, the arm draw orders and the night shadow are empty).
        let o = &model.moc().extensions.offscreens;
        let expected = (0..o.owner.len()).filter(|&s| model.offscreens[s].opacity > 0. && model.part_valid[o.owner[s] as usize]).count();
        assert!(layers <= expected && layers >= 10, "{layers} layers, {expected} offscreens with opacity");
    }
}
