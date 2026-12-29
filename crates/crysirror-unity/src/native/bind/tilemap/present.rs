// SPDX-License-Identifier: MPL-2.0
//! Tilemap cells as sprite quads and collision outlines, and the start-up
//! of tiles once their map is active in a scene.
use super::*;
use crate::native::{bind::material, lifecycle, loader::ASSET_SCENE};
use glam::{Quat, Vec2};
use std::hash::{Hash, Hasher};

/// Everything besides the cells that derived geometry depends on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Key {
    grid: CellGrid,
    anchor: Vec3,
    orientation: Mat4,
    /// Current frames of the animated cells.
    frames: u64,
    order: i32,
}

/// A tile's sprite in tilemap space, counter-clockwise from its lower left.
#[derive(Clone, Debug)]
pub(crate) struct Quad {
    pub corners: [Vec3; 4],
    pub uv: [Vec2; 4],
    pub color: [f32; 4],
    pub texture: Option<i32>,
    /// Where the tile is anchored, for depth sorting.
    pub at: Vec3,
}

/// Convex polygons in tilemap space.
pub(crate) type Outlines = Arc<Vec<Vec<Vec2>>>;

pub(super) fn orientation(e: &Engine, id: i32) -> R<Mat4> {
    // Columns: where the tile's right, up and forward point.
    let axes = |x: Vec3, y: Vec3| Mat4::from_cols(x.extend(0.0), y.extend(0.0), x.cross(y).extend(0.0), glam::Vec4::W);
    let stored = props::get_floats(e, id, "m_TileOrientationMatrix", &Mat4::IDENTITY.to_cols_array())?;
    Ok(match props::get_num(e, id, "m_TileOrientation", 0.0)? as i32 {
        0 => Mat4::IDENTITY,
        1 => axes(Vec3::X, Vec3::Z),
        2 => axes(Vec3::Y, Vec3::X),
        3 => axes(Vec3::Y, Vec3::Z),
        4 => axes(Vec3::Z, Vec3::X),
        5 => axes(Vec3::Z, Vec3::Y),
        // Custom; e00 e01 e02 e03 e10 … is row-major.
        _ => {
            let mut rows = [0f32; 16];
            rows.copy_from_slice(&stored[..16]);
            Mat4::from_cols_array(&rows).transpose()
        }
    })
}

fn state(e: &Engine, id: i32, order: i32) -> R<Key> {
    let anchor = props::get_floats(e, id, "m_TileAnchor", &[0.5, 0.5, 0.0])?;
    Ok(Key { grid: layout(e, id)?, anchor: Vec3::new(anchor[0], anchor[1], anchor[2]), orientation: orientation(e, id)?, frames: 0, order })
}

impl Key {
    fn anchor_point(&self, p: IVec3) -> Vec3 {
        if self.grid.shape == CellShape::Hexagon {
            return self.grid.cell_to_local(p.as_vec3()) + self.grid.swizzle.apply(self.anchor * self.grid.pitch());
        }
        self.grid.cell_to_local(p.as_vec3() + self.anchor)
    }
    fn tile_matrix(&self, p: IVec3, cell: &Cell) -> Mat4 {
        Mat4::from_translation(self.anchor_point(p)) * self.orientation * cell.matrix
    }
}

fn point(k: &(i32, i32, i32)) -> IVec3 {
    IVec3::new(k.0, k.1, k.2)
}

/// Hash of the frames shown by the animated cells accepted by `filter`.
fn frames(map: &Map, now: f64, rate: f32, filter: impl Fn(&Animation) -> bool) -> u64 {
    let mut hash = std::hash::DefaultHasher::new();
    for a in map.cells.values().filter_map(|c| c.animation.as_ref()).filter(|a| filter(a)) {
        a.frame(now, rate).hash(&mut hash);
    }
    hash.finish()
}

fn rate(e: &Engine, id: i32) -> R<f32> {
    Ok(props::get_num(e, id, "m_AnimationFrameRate", 1.0)? as f32)
}

/// Cells in drawing order for `TilemapRenderer.sortOrder`, back to front.
fn sort(cells: &mut [(IVec3, Cell)], shape: CellShape, order: i32) {
    let (right_first, top_first) = (order & 1 != 0, order & 2 != 0);
    let signed = |v: i32, reverse: bool| if reverse { -v } else { v };
    let isometric = matches!(shape, CellShape::Isometric | CellShape::IsometricZAsY);
    cells.sort_by_key(|(p, _)| {
        let (x, y) = (signed(p.x, right_first), signed(p.y, top_first));
        // Isometric cells overlap along the diagonal; raised cells cover
        // the lower ones of the same diagonal.
        if isometric { (signed(p.x + p.y, top_first), p.z, x) } else { (p.z, y, x) }
    });
}

/// The quads of tilemap `id` in drawing order.
pub(crate) fn quads(e: &Engine, vm: &mut Runtime, id: i32, order: i32) -> R<Arc<Vec<Quad>>> {
    let now = e.clock()?.time;
    let rate = rate(e, id)?;
    let mut key = state(e, id, order)?;
    let cached = with_map(e, vm, id, |m| {
        key.frames = frames(m, now, rate, |_| true);
        m.quads.as_ref().filter(|(k, _)| *k == key).map(|(_, q)| q.clone())
    })?;
    if let Some(quads) = cached {
        return Ok(quads);
    }
    let mut cells: Vec<(IVec3, Cell)> = with_map(e, vm, id, |m| m.cells.iter().map(|(k, c)| (point(k), c.clone())).collect())?;
    sort(&mut cells, key.grid.shape, order);
    let mut sprites = HashMap::new();
    let mut out = Vec::with_capacity(cells.len());
    for (p, cell) in &cells {
        let sprite = match &cell.animation {
            Some(a) => a.sprites.get(a.frame(now, rate)).copied().flatten(),
            None => cell.sprite,
        };
        let Some(sprite) = sprite.filter(|_| cell.color[3] > 0.0) else { continue };
        let shape = match sprites.get(&sprite) {
            Some(shape) => shape,
            None => {
                let shape = sprite_quad(e, vm, sprite)?;
                sprites.entry(sprite).or_insert(shape)
            }
        };
        let Some(([x0, y0, x1, y1], uv, texture)) = shape else { continue };
        let m = key.tile_matrix(*p, cell);
        out.push(Quad {
            corners: [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| m.transform_point3(Vec3::new(*x, *y, 0.0))),
            uv: *uv,
            color: cell.color,
            texture: *texture,
            at: key.anchor_point(*p),
        });
    }
    let out = Arc::new(out);
    with_map(e, vm, id, |m| m.quads = Some((key, out.clone())))?;
    Ok(out)
}

type SpriteQuad = ([f32; 4], [Vec2; 4], Option<i32>);

fn sprite_quad(e: &Engine, vm: &mut Runtime, sprite: i32) -> R<Option<SpriteQuad>> {
    if !e.world()?.objects.contains_key(&sprite) {
        return Ok(None);
    }
    let s = material::sprite(e, vm, sprite)?;
    if s.rect[2] <= 0.0 || s.rect[3] <= 0.0 || s.ppu <= 0.0 {
        return Ok(None);
    }
    let uv = material::sprite_uv(e, &s, false)?;
    let uv = [Vec2::new(uv.x, uv.y), Vec2::new(uv.z, uv.y), Vec2::new(uv.z, uv.w), Vec2::new(uv.x, uv.w)];
    Ok(Some((s.simple_rect(), uv, s.texture)))
}

/// Local bounds (centre, extents) of everything `id` draws.
pub(crate) fn local_bounds(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Option<(Vec3, Vec3)>> {
    let Some(map) = tilemap_beside(e, renderer)? else { return Ok(None) };
    let quads = quads(e, vm, map, sort_order(e, renderer)?)?;
    let mut corners = quads.iter().flat_map(|q| q.corners);
    let Some(first) = corners.next() else { return Ok(None) };
    let (lo, hi) = corners.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
    Ok(Some(((lo + hi) * 0.5, (hi - lo) * 0.5)))
}

pub(crate) fn sort_order(e: &Engine, renderer: i32) -> R<i32> {
    Ok(props::get_num(e, renderer, "m_SortOrder", 0.0)? as i32)
}

/// The Tilemap on the GameObject of `component`.
pub(crate) fn tilemap_beside(e: &Engine, component: i32) -> R<Option<i32>> {
    let w = e.world()?;
    let go = w.owner(component)?;
    Ok(w.go(go)?.components.iter().copied().find(|c| w.objects.get(c).is_some_and(|o| o.class == CLASS_TILEMAP)))
}

// ---------------------------------------------------------------- collision

/// Merge horizontal runs of cells, then equal runs of adjacent rows.
/// Returns cell rectangles (minimum, exclusive maximum).
fn merge(mut cells: Vec<(i32, i32)>) -> Vec<(IVec3, IVec3)> {
    cells.sort_unstable_by_key(|&(x, y)| (y, x));
    cells.dedup();
    let mut runs: Vec<(i32, i32, i32)> = Vec::new();
    for (x, y) in cells {
        match runs.last_mut() {
            Some(run) if run.2 == y && run.1 == x => run.1 += 1,
            _ => runs.push((x, x + 1, y)),
        }
    }
    let mut out: Vec<(IVec3, IVec3)> = Vec::new();
    let mut open: HashMap<(i32, i32), usize> = HashMap::new();
    for (x0, x1, y) in runs {
        if let Some(&i) = open.get(&(x0, x1)) && out[i].1.y == y {
            out[i].1.y = y + 1;
            continue;
        }
        open.insert((x0, x1), out.len());
        out.push((IVec3::new(x0, y, 0), IVec3::new(x1, y + 1, 0)));
    }
    out
}

fn outlines(e: &Engine, vm: &mut Runtime, id: i32) -> R<Outlines> {
    let now = e.clock()?.time;
    let rate = rate(e, id)?;
    let mut key = state(e, id, 0)?;
    let cached = with_map(e, vm, id, |m| {
        key.frames = frames(m, now, rate, |a| a.flags & UPDATE_PHYSICS != 0);
        m.outlines.as_ref().filter(|(k, _)| *k == key).map(|(_, o)| o.clone())
    })?;
    if let Some(outlines) = cached {
        return Ok(outlines);
    }
    let cells: Vec<(IVec3, Cell)> = with_map(e, vm, id, |m| {
        m.cells.iter().filter(|(_, c)| c.collider != 0).map(|(k, c)| (point(k), c.clone())).collect()
    })?;
    let flat = |points: Vec<Vec3>| points.into_iter().map(Vec3::truncate).collect::<Vec<Vec2>>();
    let mut out = Vec::new();
    let mut grid = Vec::new();
    let joined = key.grid.shape == CellShape::Rectangle && key.grid.cell_gap.truncate() == Vec2::ZERO;
    let mut paths: HashMap<i32, Vec<Vec<Vec2>>> = HashMap::new();
    for (p, cell) in &cells {
        if cell.collider != 1 {
            if joined { grid.push((p.x, p.y)) } else { out.push(flat(key.grid.outline(p.as_vec3()))) }
            continue;
        }
        let animated = cell.animation.as_ref().filter(|a| a.flags & UPDATE_PHYSICS != 0);
        let Some(sprite) = animated.map_or(cell.sprite, |a| a.sprites.get(a.frame(now, rate)).copied().flatten()) else { continue };
        if !paths.contains_key(&sprite) {
            paths.insert(sprite, sprite_paths(e, vm, sprite)?);
        }
        let m = key.tile_matrix(*p, cell);
        out.extend(paths[&sprite].iter().map(|path| flat(path.iter().map(|v| m.transform_point3(v.extend(0.0))).collect())));
    }
    for (lo, hi) in merge(grid) {
        let (lo, hi) = (lo.as_vec3(), hi.as_vec3());
        let corners = [lo, Vec3::new(hi.x, lo.y, 0.0), hi, Vec3::new(lo.x, hi.y, 0.0)];
        out.push(flat(corners.map(|c| key.grid.cell_to_local(c)).to_vec()));
    }
    let out = Arc::new(out);
    with_map(e, vm, id, |m| m.outlines = Some((key, out.clone())))?;
    Ok(out)
}

/// Convex pieces of the sprite's physics shape, or its rectangle.
fn sprite_paths(e: &Engine, vm: &mut Runtime, sprite: i32) -> R<Vec<Vec<Vec2>>> {
    let paths = material::physics_paths(e, sprite)?;
    if !paths.is_empty() {
        return Ok(paths.iter().flat_map(|p| super::super::physics2d::triangulate(p)).collect());
    }
    Ok(sprite_quad(e, vm, sprite)?
        .map(|([x0, y0, x1, y1], _, _)| vec![Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)])
        .into_iter()
        .collect())
}

/// Bring the outlines behind every `TilemapCollider2D` up to date.
pub(crate) fn refresh_collision(e: &Engine, vm: &mut Runtime) -> R<()> {
    let colliders = e.world()?.component_ids(CLASS_COLLIDER).to_vec();
    for collider in colliders {
        let scene = {
            let w = e.world()?;
            w.go(w.owner(collider)?)?.scene
        };
        if scene == ASSET_SCENE {
            continue;
        }
        if let Some(map) = tilemap_beside(e, collider)? {
            outlines(e, vm, map)?;
        }
    }
    Ok(())
}

/// Outlines of every tilemap that has them, by Tilemap id.
pub(crate) fn collision(e: &Engine) -> R<HashMap<i32, Outlines>> {
    Ok(e.gfx()?.tilemaps.0.iter().filter_map(|(id, m)| m.outlines.as_ref().map(|(_, o)| (*id, o.clone()))).collect())
}

// ----------------------------------------------------------------- start-up

fn live(e: &Engine, id: i32) -> R<bool> {
    let w = e.world()?;
    let go = w.owner(id)?;
    Ok(w.go(go)?.scene != ASSET_SCENE && w.active_in_hierarchy(go))
}

/// Start every tile of a map the first time the map is live.
pub(super) fn start(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if !live(e, id)? || with_map(e, vm, id, |m| std::mem::replace(&mut m.started, true))? {
        return Ok(());
    }
    let cells: Vec<IVec3> = with_map(e, vm, id, |m| m.cells.iter().filter(|(_, c)| c.tile.is_some()).map(|(k, _)| point(k)).collect())?;
    for p in cells {
        start_tile(e, vm, id, p)?;
    }
    Ok(())
}

pub(super) fn start_tile(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3) -> R<()> {
    instantiate(e, vm, id, p)?;
    let Some(cell) = cell(e, vm, id, p)? else { return Ok(()) };
    let Some(tile) = cell.tile else { return Ok(()) };
    if overrides(e, vm, tile, "StartUp", 3)? {
        let position = new_ivec(e, vm, p)?;
        let map = itilemap(e, vm, id)?;
        let object = tile_value(e, cell.instance)?;
        call_tile(e, vm, tile, "StartUp", &[position, map, object])?;
    }
    Ok(())
}

/// Create the GameObject a tile asks for, as a child of the tilemap.
pub(super) fn instantiate(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3) -> R<()> {
    let Some(cell) = cell(e, vm, id, p)? else { return Ok(()) };
    let Some(object) = cell.object.filter(|_| cell.instance.is_none()) else { return Ok(()) };
    if !e.world()?.objects.contains_key(&object) {
        return Ok(());
    }
    let (source, parent) = {
        let w = e.world()?;
        (w.wrapper(object)?, w.transform_of(w.owner(id)?)?)
    };
    let (scale, rotation, position) = state(e, id, 0)?.tile_matrix(p, &cell).to_scale_rotation_translation();
    let clone = super::super::core::clone_placed(e, vm, &source, Some(parent), |e, _, tr| {
        let mut w = e.world()?;
        let (base_rotation, base_scale) = { let t = w.tr(tr)?; (t.rotation, t.scale) };
        w.set_local_position(tr, position)?;
        w.set_local_rotation(tr, Quat::normalize(rotation * base_rotation))?;
        w.tr_mut(tr)?.scale = scale * base_scale;
        w.mark_changed(tr);
        Ok(())
    })?;
    let instance = { let w = e.world()?; w.owner(w.id(&clone)?)? };
    with_map(e, vm, id, |m| if let Some(c) = m.cells.get_mut(&key(p)) { c.instance = Some(instance) })
}

/// Once per player frame, before scripts run.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let maps = e.world()?.component_ids(CLASS_TILEMAP).to_vec();
    for &id in &maps {
        start(e, vm, id)?;
    }
    if !maps.is_empty() {
        refresh_collision(e, vm)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_tiles_merge_into_rectangles() {
        let mut cells: Vec<(i32, i32)> = (0..3).flat_map(|y| (0..4).map(move |x| (x, y))).collect();
        cells.push((6, 1));
        cells.push((0, 3));
        assert_eq!(merge(cells), vec![
            (IVec3::new(0, 0, 0), IVec3::new(4, 3, 0)),
            (IVec3::new(6, 1, 0), IVec3::new(7, 2, 0)),
            (IVec3::new(0, 3, 0), IVec3::new(1, 4, 0)),
        ]);
    }

    #[test]
    fn sort_orders_start_from_their_corner() {
        let order = |shape, n| {
            let mut cells: Vec<_> = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| (IVec3::new(x, y, 0), Cell::default())).into();
            sort(&mut cells, shape, n);
            cells.into_iter().map(|(p, _)| (p.x, p.y)).collect::<Vec<_>>()
        };
        assert_eq!(order(CellShape::Rectangle, 0), [(0, 0), (1, 0), (0, 1), (1, 1)]);
        assert_eq!(order(CellShape::Rectangle, 1), [(1, 0), (0, 0), (1, 1), (0, 1)]);
        assert_eq!(order(CellShape::Rectangle, 2), [(0, 1), (1, 1), (0, 0), (1, 0)]);
        assert_eq!(order(CellShape::Isometric, 3), [(1, 1), (1, 0), (0, 1), (0, 0)]);
    }
}
