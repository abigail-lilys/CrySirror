// SPDX-License-Identifier: MPL-2.0
//! Camera-projected 2D presentation for `SpriteRenderer` (class 212) and
//! `TextMesh` (class 102) components.
//!
//! Items are culled by each screen camera's layer mask and near/far planes,
//! sorted in Unity 2D order (sorting layer, sorting order, camera depth
//! back-to-front, instance id), and projected into `ProjectedMesh` quads.
use super::{Clip, Corner, DrawPart, Group, canvas_geometry, draw_report};
use crate::managed;
use crate::native::{
    Engine, R,
    bind::{camera, material, misc_core, props, renderer, sorting, text},
    loader::ASSET_SCENE,
    world::Kind,
};
use crate::native::bind::tilemap::{self, present::{self, Quad}};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::projected_mesh::Part;
use glam::{Vec2, Vec3, Vec4};

use crate::native::bind::sprite_data::{modern_flip, modern_sort_point};

const CLASS_MESH_RENDERER: i32 = 23;
const CLASS_TEXT_MESH: i32 = 102;
const CLASS_SPRITE_RENDERER: i32 = 212;

pub(crate) fn rgba_color(f: &managed::Fields, key: &str, default: [f32; 4]) -> Vec4 {
    if let Some(v) = props::floats(props::field(f, key), 4) {
        return Vec4::new(v[0], v[1], v[2], v[3]);
    }
    if let Some(managed::Value::Struct(s)) = props::field(f, key)
        && let Some(rgba) = s.int("rgba")
    {
        let u = rgba as u32;
        return Vec4::new(
            (u & 0xff) as f32 / 255.0,
            ((u >> 8) & 0xff) as f32 / 255.0,
            ((u >> 16) & 0xff) as f32 / 255.0,
            ((u >> 24) & 0xff) as f32 / 255.0,
        );
    }
    Vec4::from_array(default)
}

enum ItemKind {
    Sprite {
        renderer: i32,
        go: i32,
        tr: i32,
    },
    TextMesh {
        text_mesh: i32,
        mesh_renderer: Option<i32>,
        go: i32,
        tr: i32,
    },
    /// A SpriteRendererGroup row (index into the group).
    Group(usize),
    /// Consecutive tiles of one Tilemap.
    Tiles {
        renderer: i32,
        go: i32,
        quads: std::sync::Arc<Vec<Quad>>,
        range: std::ops::Range<usize>,
        matrix: glam::Mat4,
        color: Vec4,
    },
}

struct SortedItem {
    path: Vec<sorting::Key>,
    sorting_layer: i32,
    sorting_order: i32,
    depth: f32,
    sort_center: bool,
    kind: ItemKind,
}

fn new_part() -> Part {
    Part {
        program: None,
        depth_test: false,
        depth_write: false,
        vertices: Vec::new(),
        indices: Vec::new(),
        texture: None,
        blend: None,
        add: [0.0; 3],
        linear: true,
    }
}

pub(crate) fn emit(e: &Engine, vm: &mut Runtime, screen: Vec2, groups: &mut Vec<Group>) -> R<()> {
    crate::native::bind::sprite_shape::refresh(e, vm)?;
    let mut visible = std::collections::HashSet::new();
    let cameras = camera::cameras(e)?;
    let native_sort_points = modern_sort_point::supported(e, vm);
    let native_flips = modern_flip::supported(e, vm);
    let mut sort_centers = std::collections::HashMap::<i32, Vec3>::new();
    for (cam_idx, cam) in cameras.into_iter().enumerate() {
        let (cam_fields, _) = props::component_fields(e, cam)?;
        if !super::screen_camera(&cam_fields) {
            continue;
        }
        let view = camera::view(e, cam)?;
        if view.pixel[2] <= 0.0 || view.pixel[3] <= 0.0 {
            continue;
        }
        let culling_mask = super::static_world::mask_value(&cam_fields, "m_CullingMask");
        let near = cam_fields.float("near clip plane").unwrap_or(0.3) as f32;
        let far = cam_fields.float("far clip plane").unwrap_or(1000.0) as f32;
        let sort_centers_for_view = native_sort_points
            && cam_fields.bool("orthographic").unwrap_or(false)
            && matches!(
                props::num(props::field(&cam_fields, "crysirror.transparencySortMode"))
                    .unwrap_or(0.) as i32,
                0 | 2
            );
        let clip: Clip = [
            view.pixel[0],
            view.pixel[1],
            view.pixel[0] + view.pixel[2],
            view.pixel[1] + view.pixel[3],
        ];

        let depth_of = sorting::Depth::of(e, &cam_fields, view.world_to_camera)?;
        let mut items = Vec::new();
        {
            let w = e.world()?;
            for &rid in w.component_ids(CLASS_SPRITE_RENDERER).iter().chain(w.component_ids(crate::native::bind::sprite_shape::CLASS)) {
                let Some(o) = w.objects.get(&rid) else { continue };
                let Kind::Component(c) = &o.kind else { continue };
                if !c.enabled || c.fields.bool("m_ForceRenderingOff")==Some(true) || !w.active_in_hierarchy(c.go) {
                    continue;
                }
                let Ok(go) = w.go(c.go) else { continue };
                if go.scene == ASSET_SCENE || !super::static_world::layer_matches(culling_mask, go.layer) {
                    continue;
                }
                let Ok(tr) = w.transform_of(c.go) else { continue };
                let Ok(pos) = w.world_position(tr) else { continue };
                let depth = -(view.world_to_camera * pos.extend(1.0)).z;
                if depth < near - 1e-3 || depth > far + 1e-3 {
                    continue;
                }
                let (sorting_layer, sorting_order) = misc_core::sorting_key(e, &c.fields);
                items.push(SortedItem {
                    sorting_layer,
                    sorting_order,
                    depth,
                    path: sorting::path(e,&w,tr,&depth_of,sorting::Key(sorting_layer,sorting_order,depth_of.at(pos),rid))?,
                    sort_center: sort_centers_for_view && modern_sort_point::uses_center(o.class, &c.fields),
                    kind: ItemKind::Sprite {
                        renderer: rid,
                        go: c.go,
                        tr,
                    },
                });
            }
            for &tid in w.component_ids(CLASS_TEXT_MESH) {
                let Some(o) = w.objects.get(&tid) else { continue };
                let Kind::Component(c) = &o.kind else { continue };
                if !w.active_in_hierarchy(c.go) {
                    continue;
                }
                let Ok(go) = w.go(c.go) else { continue };
                if go.scene == ASSET_SCENE || !super::static_world::layer_matches(culling_mask, go.layer) {
                    continue;
                }
                let mesh_renderer = go.components.iter().find_map(|&id| {
                    let o = w.objects.get(&id)?;
                    let Kind::Component(renderer) = &o.kind else { return None };
                    (o.class == CLASS_MESH_RENDERER).then_some((id, renderer))
                });
                if mesh_renderer.is_some_and(|(_, renderer)| !renderer.enabled) {
                    continue;
                }
                let Ok(tr) = w.transform_of(c.go) else { continue };
                let Ok(pos) = w.world_position(tr) else { continue };
                let depth = -(view.world_to_camera * pos.extend(1.0)).z;
                if depth < near - 1e-3 || depth > far + 1e-3 {
                    continue;
                }
                let (sorting_layer, sorting_order) = mesh_renderer
                    .map(|(_, renderer)| misc_core::sorting_key(e, &renderer.fields))
                    .unwrap_or((0, 0));
                items.push(SortedItem {
                    sorting_layer,
                    sorting_order,
                    depth,
                    path: sorting::path(e,&w,tr,&depth_of,sorting::Key(sorting_layer,sorting_order,depth_of.at(pos),tid))?,
                    sort_center: false,
                    kind: ItemKind::TextMesh {
                        text_mesh: tid,
                        mesh_renderer: mesh_renderer.map(|(id, _)| id),
                        go: c.go,
                        tr,
                    },
                });
            }
        }

        if sort_centers_for_view {
            for item in &mut items {
                let ItemKind::Sprite { renderer, .. } = &item.kind else { continue };
                if !item.sort_center || item.path.len() != 1 {
                    continue;
                }
                // Center and pivot alter only sort depth. Read the shared
                // bounds once across this frame's cameras. Keep clipping and
                // the enclosing SortingGroup priority on their old routes.
                let center = if let Some(center) = sort_centers.get(renderer) {
                    *center
                } else {
                    let center = renderer::world_bounds(e, vm, *renderer)?.0;
                    sort_centers.insert(*renderer, center);
                    center
                };
                let depth = -(view.world_to_camera * center.extend(1.0)).z;
                if depth.is_finite() {
                    item.depth = depth;
                    item.path[0].2 = depth;
                }
            }
        }

        for rid in e.world()?.component_ids(tilemap::CLASS_RENDERER).to_vec() {
            let (go, matrix, sorting_layer, sorting_order, mut path, depth) = {
                let w = e.world()?;
                let Kind::Component(c) = &w.obj(rid)?.kind else { continue };
                if !c.enabled || c.fields.bool("m_ForceRenderingOff") == Some(true) || !w.active_in_hierarchy(c.go) {
                    continue;
                }
                let go = w.go(c.go)?;
                if go.scene == ASSET_SCENE || !super::static_world::layer_matches(culling_mask, go.layer) {
                    continue;
                }
                let tr = w.transform_of(c.go)?;
                let position = w.world_position(tr)?;
                let depth = -(view.world_to_camera * position.extend(1.0)).z;
                let (layer, order) = misc_core::sorting_key(e, &c.fields);
                let path = sorting::path(e, &w, tr, &depth_of, sorting::Key(layer, order, depth_of.at(position), rid))?;
                (c.go, w.world_matrix(tr)?, layer, order, path, depth)
            };
            if depth < near - 1e-3 || depth > far + 1e-3 {
                continue;
            }
            let Some(map) = present::tilemap_beside(e, rid)? else { continue };
            let quads = present::quads(e, vm, map, present::sort_order(e, rid)?)?;
            let (fields, _) = props::component_fields(e, map)?;
            let mut color = rgba_color(&fields, "m_Color", [1.0; 4]);
            if let Some(Some(material)) = renderer::shared_materials(e, vm, rid)?.first().copied()
                && let Some(tint) = material::material(e, vm, material)?.colors.get("_Color").copied()
            {
                color *= tint;
            }
            if color.w <= 0.0 || quads.is_empty() {
                continue;
            }
            // Individual mode lets other renderers sort between the tiles.
            let individual = props::get_num(e, rid, "m_Mode", 0.0)? as i32 == 1 && path.len() == 1;
            let depths: Vec<f32> = if individual {
                quads.iter().map(|q| depth_of.at(matrix.transform_point3(q.at))).collect()
            } else {
                Vec::new()
            };
            let mut start = 0;
            while start < quads.len() {
                let end = if individual {
                    start + depths[start..].iter().take_while(|d| **d == depths[start]).count().max(1)
                } else {
                    quads.len()
                };
                if individual {
                    path[0].2 = depths[start];
                }
                items.push(SortedItem {
                    path: path.clone(),
                    sorting_layer,
                    sorting_order,
                    depth,
                    sort_center: false,
                    kind: ItemKind::Tiles { renderer: rid, go, quads: quads.clone(), range: start..end, matrix, color },
                });
                start = end;
            }
        }

        let group = e.gfx()?.sprites.group.clone();
        for (index, row) in group.iter().enumerate() {
            if !super::static_world::layer_matches(culling_mask, row.layer) {
                continue;
            }
            let depth = -(view.world_to_camera * row.matrix.w_axis).z;
            if depth < near - 1e-3 || depth > far + 1e-3 {
                continue;
            }
            let mut keys = managed::Fields::default();
            props::set_field(&mut keys, "m_SortingLayerID", managed::Value::Int(i64::from(row.sorting_layer)));
            props::set_field(&mut keys, "m_SortingOrder", managed::Value::Int(i64::from(row.sorting_order)));
            let (sorting_layer, sorting_order) = misc_core::sorting_key(e, &keys);
            items.push(SortedItem {
                sorting_layer,
                sorting_order,
                depth,
                path: vec![sorting::Key(sorting_layer, sorting_order, depth_of.at(row.matrix.w_axis.truncate()), i32::MIN + index as i32)],
                sort_center: false,
                kind: ItemKind::Group(index),
            });
        }

        if items.is_empty() {
            continue;
        }
        // Unity 2D sorting: sortingLayer ascending, sortingOrder ascending,
        // farther from camera first (depth descending), then stable id.
        items.sort_by(|a, b| sorting::compare(&a.path,&b.path));

        let mut parts = Vec::new();
        for item in items {
            match item.kind {
                ItemKind::Sprite { renderer: rid, go, tr } => {
                    let shape=e.gfx()?.shapes.get(&rid).cloned();
                    if let Some(shape)=shape {
                        let matrix=e.world()?.world_matrix(tr)?;
                        let m=&shape.mesh;
                        for (sub,texture) in m.submeshes.iter().zip(&shape.textures){
                            let mut part=new_part();
                            let mut geom=canvas_geometry::Geometry::new(&mut part,screen.y);
                            for t in sub.indices.chunks_exact(3){
                                geom.triangle([0,1,2].map(|k|{
                                    let i=t[k] as usize;
                                    let sp=view.world_to_screen(matrix.transform_point3(m.positions[i]));
                                    Corner{p:Vec2::new(sp.x,sp.y),uv:m.uv[0][i].truncate().truncate(),color:Vec4::ONE}
                                }),Some(clip));
                            }
                            if !part.indices.is_empty(){visible.insert(rid);parts.push(DrawPart{texture:*texture,part,label:draw_report().is_some().then(||format!("SpriteShape {rid}"))});}
                        }
                        continue;
                    }
                    let Some(sid) = props::object_id(e, vm, rid, "m_Sprite")? else { continue };
                    let s = material::sprite(e, vm, sid)?;
                    if s.rect[2] <= 0.0 || s.rect[3] <= 0.0 || s.ppu <= 0.0 {
                        continue;
                    }
                    let (fields, _) = props::component_fields(e, rid)?;
                    let mut color = rgba_color(&fields, "m_Color", [1.0; 4]);
                    if let Some(Some(mat_id)) = renderer::shared_materials(e, vm, rid)?.first().copied() {
                        let mat = material::material(e, vm, mat_id)?;
                        if let Some(tint) = mat.colors.get("_Color").copied() {
                            color *= tint;
                        }
                    }
                    if color.w <= 0.0 {
                        continue;
                    }
                    let mode = props::get_num(e, rid, "m_DrawMode", 0.0)? as i32;
                    let (w_full, h_full) = if mode == 0 {
                        (s.rect[2] / s.ppu, s.rect[3] / s.ppu)
                    } else {
                        let sz = props::get_floats(e, rid, "m_Size", &[s.rect[2] / s.ppu, s.rect[3] / s.ppu])?;
                        (sz[0], sz[1])
                    };
                    let ox = -s.pivot.x * w_full;
                    let oy = -s.pivot.y * h_full;
                    let [x0, y0, x1, y1] = if mode == 0 { s.simple_rect() } else { [ox, oy, ox + w_full, oy + h_full] };
                    let uv = material::sprite_uv(e, &s, false)?;
                    let flip_x = props::get_num(e, rid, "m_FlipX", 0.0)? != 0.0;
                    let flip_y = props::get_num(e, rid, "m_FlipY", 0.0)? != 0.0;
                    let (u0, u1) = if flip_x { (uv.z, uv.x) } else { (uv.x, uv.z) };
                    let (v0, v1) = if flip_y { (uv.w, uv.y) } else { (uv.y, uv.w) };
                    let mut matrix = e.world()?.world_matrix(tr)?;
                    // Mesh-backed Simple sprites already reflect their
                    // vertices below. The default quad needs the same
                    // effect about the pivot, in addition to reversing UV.
                    let (x0, x1) = modern_flip::reflect_range(x0, x1, native_flips && mode == 0 && flip_x);
                    let (y0, y1) = modern_flip::reflect_range(y0, y1, native_flips && mode == 0 && flip_y);
                    let local = [
                        (Vec3::new(x0, y0, 0.0), Vec2::new(u0, v0)),
                        (Vec3::new(x1, y0, 0.0), Vec2::new(u1, v0)),
                        (Vec3::new(x1, y1, 0.0), Vec2::new(u1, v1)),
                        (Vec3::new(x0, y1, 0.0), Vec2::new(u0, v1)),
                    ];
                    let snap = e.gfx()?.sprites.snap;
                    let retail_2019 = e.unity_version == "2019.4.9f1";
                    if retail_2019 {
                        crate::native::bind::sprite_data::snap_translation_2019(&mut matrix, snap);
                    }
                    let project = |lp: Vec3, luv: Vec2, color| {
                        let mut world = matrix.transform_point3(lp);
                        if !retail_2019 && snap > 0.0 && snap.is_finite() {
                            world.x = (world.x / snap).round() * snap;
                            world.y = (world.y / snap).round() * snap;
                        }
                        let sp = view.world_to_screen(world);
                        Corner {
                            p: Vec2::new(sp.x, sp.y),
                            uv: luv,
                            color,
                        }
                    };
                    let mut part = new_part();
                    let mut geom = canvas_geometry::Geometry::new(&mut part, screen.y);
                    if mode == 0 && let Some(data) = crate::native::bind::sprite_data::geometry(e, vm, sid, rid)? {
                        let corners = data.vertices.into_iter().map(|(mut lp, uv, tint)| {
                            if flip_x { lp.x = -lp.x; }
                            if flip_y { lp.y = -lp.y; }
                            project(lp, uv, color * tint)
                        }).collect::<Vec<_>>();
                        for tri in data.triangles {
                            geom.triangle(tri.map(|i| corners[i]), Some(clip));
                        }
                    } else {
                        let c = local.map(|(lp, uv)| project(lp, uv, color));
                        geom.triangle([c[0], c[1], c[2]], Some(clip));
                        geom.triangle([c[0], c[2], c[3]], Some(clip));
                    }
                    if !part.indices.is_empty() {
                        let label = draw_report().is_some().then(|| {
                            let w = e.world().ok()?;
                            let tex_name = s.texture.and_then(|t| w.obj(t).ok().map(|o| o.name.clone())).unwrap_or_default();
                            Some(format!(
                                "Sprite {} layer={} order={} depth={:.2} tex={tex_name} color={:?}",
                                w.path(go), item.sorting_layer, item.sorting_order, item.depth, color.to_array()
                            ))
                        }).flatten();
                        visible.insert(rid);
                        parts.push(DrawPart {
                            texture: s.texture,
                            part,
                            label,
                        });
                    }
                }
                ItemKind::Tiles { renderer: rid, go, quads, range, matrix, color } => {
                    for run in quads[range].chunk_by(|a, b| a.texture == b.texture) {
                        let mut part = new_part();
                        let mut geom = canvas_geometry::Geometry::new(&mut part, screen.y);
                        for quad in run {
                            let p = quad.corners.map(|c| view.world_to_screen(matrix.transform_point3(c)).truncate());
                            let (lo, hi) = p.iter().fold((p[0], p[0]), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
                            if hi.x < clip[0] || lo.x > clip[2] || hi.y < clip[1] || lo.y > clip[3] {
                                continue;
                            }
                            let tint = color * Vec4::from_array(quad.color);
                            let c: [Corner; 4] = std::array::from_fn(|i| Corner { p: p[i], uv: quad.uv[i], color: tint });
                            geom.triangle([c[0], c[1], c[2]], Some(clip));
                            geom.triangle([c[0], c[2], c[3]], Some(clip));
                        }
                        if part.indices.is_empty() {
                            continue;
                        }
                        let label = if draw_report().is_some() {
                            Some(format!("Tilemap {} layer={} order={}", e.world()?.path(go), item.sorting_layer, item.sorting_order))
                        } else {
                            None
                        };
                        visible.insert(rid);
                        parts.push(DrawPart { texture: run[0].texture, part, label });
                    }
                }
                ItemKind::Group(index) => {
                    let row = &group[index];
                    let s = material::sprite(e, vm, row.sprite)?;
                    if s.rect[2] <= 0.0 || s.rect[3] <= 0.0 || s.ppu <= 0.0 {
                        continue;
                    }
                    let mut color = Vec4::from_array(row.color);
                    if row.material != 0 && e.world()?.objects.contains_key(&row.material) {
                        if let Some(tint) = material::material(e, vm, row.material)?.colors.get("_Color").copied() {
                            color *= tint;
                        }
                    }
                    if color.w <= 0.0 {
                        continue;
                    }
                    let (w_full, h_full) = (s.rect[2] / s.ppu, s.rect[3] / s.ppu);
                    let (x0, y0) = (-s.pivot.x * w_full, -s.pivot.y * h_full);
                    let uv = material::sprite_uv(e, &s, false)?;
                    let corners = [
                        (Vec3::new(x0, y0, 0.0), Vec2::new(uv.x, uv.y)),
                        (Vec3::new(x0 + w_full, y0, 0.0), Vec2::new(uv.z, uv.y)),
                        (Vec3::new(x0 + w_full, y0 + h_full, 0.0), Vec2::new(uv.z, uv.w)),
                        (Vec3::new(x0, y0 + h_full, 0.0), Vec2::new(uv.x, uv.w)),
                    ]
                    .map(|(lp, luv)| {
                        let sp = view.world_to_screen(row.matrix.transform_point3(lp));
                        Corner { p: Vec2::new(sp.x, sp.y), uv: luv, color }
                    });
                    let mut part = new_part();
                    let mut geom = canvas_geometry::Geometry::new(&mut part, screen.y);
                    geom.triangle([corners[0], corners[1], corners[2]], Some(clip));
                    geom.triangle([corners[0], corners[2], corners[3]], Some(clip));
                    if !part.indices.is_empty() {
                        let texture = if row.texture != 0 { Some(row.texture) } else { s.texture };
                        let label = draw_report().is_some().then(|| format!("SpriteRendererGroup {index}"));
                        parts.push(DrawPart { texture, part, label });
                    }
                }
                ItemKind::TextMesh {
                    text_mesh: tid,
                    mesh_renderer,
                    go,
                    tr,
                } => {
                    let (fields, _) = props::component_fields(e, tid)?;
                    let body = fields.string("m_Text").unwrap_or("");
                    if body.is_empty() {
                        continue;
                    }
                    let font_opt = props::object_id(e, vm, tid, "m_Font")?;
                    let font_size = props::get_num(e, tid, "m_FontSize", 0.0)? as i32;
                    let char_size = props::get_num(e, tid, "m_CharacterSize", 1.0)? as f32;
                    let line_spacing = props::get_num(e, tid, "m_LineSpacing", 1.0)? as f32;
                    let anchor = props::get_num(e, tid, "m_Anchor", 0.0)? as i32;
                    let alignment = props::get_num(e, tid, "m_Alignment", 0.0)? as i32;
                    let style = props::get_num(e, tid, "m_FontStyle", 0.0)? as u8;
                    let rich = props::get_num(e, tid, "m_RichText", 1.0)? != 0.0;
                    let offset_z = props::get_num(e, tid, "m_OffsetZ", 0.0)? as f32;
                    let mut color = rgba_color(&fields, "m_Color", [1.0; 4]);
                    if let Some(mr) = mesh_renderer
                        && let Some(Some(mat_id)) = renderer::shared_materials(e, vm, mr)?.first().copied()
                    {
                        let mat = material::material(e, vm, mat_id)?;
                        if let Some(tint) = mat.colors.get("_Color").copied() {
                            color *= tint;
                        }
                    }
                    let color_u8 = color
                        .to_array()
                        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                    let Some((tex_id, quads)) = text::text_mesh_quads(
                        e,
                        vm,
                        font_opt,
                        body,
                        font_size,
                        char_size,
                        line_spacing,
                        anchor,
                        alignment,
                        style,
                        rich,
                        offset_z,
                        color_u8,
                    )?
                    else {
                        continue;
                    };
                    let matrix = e.world()?.world_matrix(tr)?;
                    let mut part = new_part();
                    let mut geom = canvas_geometry::Geometry::new(&mut part, screen.y);
                    for q in quads {
                        let qc = Vec4::from_array(q.color.map(|b| b as f32 / 255.0));
                        let c: [Corner; 4] = [0, 1, 2, 3].map(|k| {
                            let sp = view.world_to_screen(matrix.transform_point3(q.corners[k]));
                            Corner {
                                p: Vec2::new(sp.x, sp.y),
                                uv: q.uv[k],
                                color: qc,
                            }
                        });
                        geom.triangle([c[0], c[1], c[2]], Some(clip));
                        geom.triangle([c[0], c[2], c[3]], Some(clip));
                    }
                    if !part.indices.is_empty() {
                        let label = draw_report().is_some().then(|| {
                            let w = e.world().ok()?;
                            let preview: String = body.chars().take(24).collect();
                            Some(format!(
                                "TextMesh {} layer={} order={} depth={:.2} text={preview:?}",
                                w.path(go), item.sorting_layer, item.sorting_order, item.depth
                            ))
                        }).flatten();
                        visible.extend(mesh_renderer);
                        parts.push(DrawPart {
                            texture: Some(tex_id),
                            part,
                            label,
                        });
                    }
                }
            }
        }
        if !parts.is_empty() {
            groups.push(Group {
                camera: None,
                key: (-1, cam_idx as i32, 0, cam_idx),
                parts,
            });
        }
    }
    e.gfx()?.visible_sprites = visible;
    Ok(())
}

#[cfg(test)]
#[path = "sprites/renderer_sorting_tests.rs"]
mod renderer_sorting_tests;

#[cfg(test)]
#[path = "sprites/sort_point_tests.rs"]
mod sort_point_tests;

#[cfg(test)]
#[path = "sprites/flip_geometry_tests.rs"]
mod flip_geometry_tests;

#[cfg(test)]
#[path = "sprites/appearance_tests.rs"]
mod appearance_tests;
