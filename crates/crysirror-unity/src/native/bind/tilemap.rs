// SPDX-License-Identifier: MPL-2.0
//! Grid, GridLayout and Tilemap.
//!
//! Grid properties are serialized component state; `crysirror_scene::grid`
//! converts between cells and local space.
//!
//! A Tilemap keeps its cells (tile, sprite, colour, matrix, object to
//! instantiate, flags, collider type, animation) here, initialised from the
//! serialized `m_Tiles` map and its shared arrays. Setting or refreshing a
//! tile asks the managed tile for its data through
//! `TileBase.GetTileDataNoRef` with the player's `ITilemap` instance, as the
//! native player does; flags lock the colour and matrix against later
//! per-cell writes. `present` turns the cells into sprite quads and collision
//! outlines and starts tiles when their map becomes active; `modern` holds
//! the calls added since Unity 2020.
use super::{on, props};
use crate::managed;
use crate::native::{Engine, R, Shared, host, math::boolean};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_scene::grid::{CellGrid, CellShape, Swizzle};
use glam::{IVec3, Mat4, Vec3};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

mod buffers;
mod modern;
pub(crate) mod present;

pub(crate) const CLASS_GRID: i32 = 156049354;
pub(crate) const CLASS_TILEMAP: i32 = 1839735485;
pub(crate) const CLASS_RENDERER: i32 = 483693784;
pub(crate) const CLASS_COLLIDER: i32 = 19719996;

const G: &str = "UnityEngine.Grid";
const GL: &str = "UnityEngine.GridLayout";
const TM: &str = "UnityEngine.Tilemaps.Tilemap";
const TR: &str = "UnityEngine.Tilemaps.TilemapRenderer";

fn swizzle_of(s: i32) -> Swizzle {
    [Swizzle::Xyz, Swizzle::Xzy, Swizzle::Yxz, Swizzle::Yzx, Swizzle::Zxy, Swizzle::Zyx][s.clamp(0, 5) as usize]
}

/// The Grid component governing `id` (itself if it is a Grid, otherwise
/// the nearest Grid on an ancestor).
fn grid_of(e: &Engine, id: i32) -> R<Option<i32>> {
    let w = e.world()?;
    let mut go = Some(w.owner(id)?);
    for _ in 0..4096 {
        let Some(g) = go else { return Ok(None) };
        if let Some(&c) = w.go(g)?.components.iter().find(|&&c| w.objects.get(&c).is_some_and(|o| o.class == CLASS_GRID)) {
            return Ok(Some(c));
        }
        go = w.tr(w.transform_of(g)?)?.parent.and_then(|p| w.owner(p).ok());
    }
    Err(host("cyclic transform hierarchy"))
}

fn layout(e: &Engine, id: i32) -> R<CellGrid> {
    let Some(grid) = grid_of(e, id)? else { return Ok(CellGrid::default()) };
    let v = |p: &str, d: [f32; 3]| -> R<Vec3> { let f = props::get_floats(e, grid, p, &d)?; Ok(Vec3::new(f[0], f[1], f[2])) };
    let shape = match props::get_num(e, grid, "m_CellLayout", 0.0)? as i32 {
        0 => CellShape::Rectangle,
        1 => CellShape::Hexagon,
        2 => CellShape::Isometric,
        3 => CellShape::IsometricZAsY,
        n => return Err(host(format!("GridLayout: unknown cell layout {n}"))),
    };
    Ok(CellGrid {
        shape,
        swizzle: swizzle_of(props::get_num(e, grid, "m_CellSwizzle", 0.0)? as i32),
        cell_size: v("m_CellSize", [1.0, 1.0, 0.0])?,
        cell_gap: v("m_CellGap", [0.0; 3])?,
    })
}

fn world_matrix(e: &Engine, id: i32) -> R<Mat4> {
    let w = e.world()?;
    let tr = w.transform_of(w.owner(id)?)?;
    w.world_matrix(tr)
}

fn ivec(e: &Engine, vm: &mut Runtime, v: &Value) -> R<IVec3> {
    let c = e.layouts.read(vm, "UnityEngine.Vector3Int", v)?;
    Ok(IVec3::new(c[0] as i32, c[1] as i32, c[2] as i32))
}

fn put_ivec(e: &Engine, vm: &mut Runtime, out: &Value, v: IVec3) -> R<()> {
    e.layouts.write(vm, "UnityEngine.Vector3Int", out, &[v.x as f32, v.y as f32, v.z as f32])
}

fn put_bounds(e: &Engine, vm: &mut Runtime, out: &Value, center: Vec3, size: Vec3) -> R<()> {
    let h = size.abs() * 0.5;
    e.layouts.write(vm, "UnityEngine.Bounds", out, &[center.x, center.y, center.z, h.x, h.y, h.z])
}

// ------------------------------------------------------------- tilemap data

/// Sprite animation of one cell, on the player's scaled clock.
#[derive(Clone, Debug)]
struct Animation {
    sprites: Arc<[Option<i32>]>,
    speed: f32,
    /// Animation time minus clock time while running.
    offset: f64,
    /// Animation time while paused.
    held: Option<f64>,
    flags: i32,
}

const LOOP_ONCE: i32 = 1;
const PAUSE_ANIMATION: i32 = 2;
const UPDATE_PHYSICS: i32 = 4;

impl Animation {
    fn time(&self, now: f64) -> f64 {
        self.held.unwrap_or(now + self.offset)
    }
    fn set_time(&mut self, now: f64, time: f64) {
        match &mut self.held {
            Some(held) => *held = time,
            None => self.offset = time - now,
        }
    }
    fn set_flags(&mut self, now: f64, flags: i32) {
        let time = self.time(now);
        self.flags = flags;
        self.held = (flags & PAUSE_ANIMATION != 0).then_some(time);
        self.set_time(now, time);
    }
    fn frame(&self, now: f64, rate: f32) -> usize {
        let count = self.sprites.len().max(1) as f64;
        let frame = (self.time(now) * f64::from(self.speed * rate)).floor();
        (if self.flags & LOOP_ONCE != 0 { frame.clamp(0.0, count - 1.0) } else { frame.rem_euclid(count) }) as usize
    }
}

#[derive(Clone, Debug)]
struct Cell {
    tile: Option<i32>,
    sprite: Option<i32>,
    color: [f32; 4],
    matrix: Mat4,
    object: Option<i32>,
    /// The live clone of `object`.
    instance: Option<i32>,
    flags: i32,
    collider: i32,
    animation: Option<Animation>,
}

impl Default for Cell {
    fn default() -> Self {
        Self { tile: None, sprite: None, color: [1.0; 4], matrix: Mat4::IDENTITY, object: None, instance: None, flags: 0, collider: 0, animation: None }
    }
}

const LOCK_COLOR: i32 = 1;
const LOCK_TRANSFORM: i32 = 2;

#[derive(Clone, Debug, Default)]
struct Map {
    cells: BTreeMap<(i32, i32, i32), Cell>,
    origin: IVec3,
    size: IVec3,
    /// Tiles have had `StartUp` and their objects exist.
    started: bool,
    /// Derived geometry; dropped by `edit`.
    quads: Option<(present::Key, Arc<Vec<present::Quad>>)>,
    outlines: Option<(present::Key, present::Outlines)>,
    /// Changed cells awaiting `Tilemap.SendAndClearSyncTileBuffer`.
    pending: Vec<IVec3>,
}

#[derive(Default)]
pub(crate) struct State(HashMap<i32, Map>);

impl State {
    pub(crate) fn forget(&mut self, id: i32) {
        self.0.remove(&id);
    }
    /// An instantiated copy starts from its original's current cells.
    pub(crate) fn copy(&mut self, from: i32, to: i32) {
        if let Some(mut map) = self.0.get(&from).cloned() {
            map.started = false;
            map.pending.clear();
            for cell in map.cells.values_mut() {
                cell.instance = None;
            }
            self.0.insert(to, map);
        }
    }
    /// A changed atlas moves every sprite that came from it.
    pub(crate) fn forget_quads(&mut self) {
        self.0.values_mut().for_each(|m| m.quads = None);
    }
}

fn key(p: IVec3) -> (i32, i32, i32) {
    (p.x, p.y, p.z)
}

fn pptr_id(e: &Engine, vm: &mut Runtime, file: Option<usize>, v: Option<&managed::Value>) -> R<Option<i32>> {
    match v {
        Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => Ok(Some(p.path_id as i32)),
        Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file {
            Some(file) => {
                let v = crate::native::loader::load_pptr(e, vm, file, *p)?;
                Ok(e.world()?.try_id(&v))
            }
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

fn ref_array<'a>(f: &'a managed::Fields, name: &str) -> &'a [managed::Value] {
    match props::field(f, name) {
        Some(managed::Value::Array(v)) => v,
        _ => &[],
    }
}

fn ivec_field(f: &managed::Fields, name: &str, default: IVec3) -> IVec3 {
    match props::floats(props::field(f, name), 3) {
        Some(c) => IVec3::new(c[0] as i32, c[1] as i32, c[2] as i32),
        None => default,
    }
}

fn animation(sprites: Vec<Option<i32>>, speed: f32, start: f64, flags: i32) -> Animation {
    let held = (flags & PAUSE_ANIMATION != 0).then_some(start);
    Animation { sprites: sprites.into(), speed, offset: start, held, flags }
}

/// Cells of the serialized `m_Tiles` map, indexing the shared arrays.
fn load_map(e: &Engine, vm: &mut Runtime, id: i32) -> R<Map> {
    let (f, file) = props::component_fields(e, id)?;
    let data = |entry: &managed::Value| match entry {
        managed::Value::Struct(s) => props::field(s, "m_Data").cloned(),
        _ => None,
    };
    let assets: Vec<Option<managed::Value>> = ref_array(&f, "m_TileAssetArray").iter().map(data).collect();
    let sprites: Vec<Option<managed::Value>> = ref_array(&f, "m_TileSpriteArray").iter().map(data).collect();
    let objects: Vec<Option<managed::Value>> = ref_array(&f, "m_TileObjectToInstantiateArray").iter().map(data).collect();
    let colors: Vec<[f32; 4]> = ref_array(&f, "m_TileColorArray").iter().map(|x| data(x).and_then(|d| props::floats(Some(&d), 4)).map_or([1.0; 4], |c| [c[0], c[1], c[2], c[3]])).collect();
    let matrices: Vec<Mat4> = ref_array(&f, "m_TileMatrixArray").iter().map(|x| data(x).and_then(|d| props::floats(Some(&d), 16)).map_or(Mat4::IDENTITY, |m| {
        // e00 e01 e02 e03 e10 … is row-major.
        let mut a = [0f32; 16];
        a.copy_from_slice(&m[..16]);
        Mat4::from_cols_array(&a).transpose()
    })).collect();
    let mut map = Map { origin: ivec_field(&f, "m_Origin", IVec3::ZERO), size: ivec_field(&f, "m_Size", IVec3::ZERO), ..Map::default() };
    for entry in ref_array(&f, "m_Tiles").to_vec() {
        let managed::Value::Struct(pair) = entry else { continue };
        let pos = ivec_field(&pair, "first", IVec3::ZERO);
        let Some(managed::Value::Struct(t)) = props::field(&pair, "second").cloned() else { continue };
        let index = |n: &str| props::num(props::field(&t, n)).map(|v| v as i64).filter(|v| *v >= 0 && *v < 65535).map(|v| v as usize);
        let mut cell = Cell::default();
        if let Some(i) = index("m_TileIndex") {
            cell.tile = pptr_id(e, vm, file, assets.get(i).and_then(Option::as_ref))?;
        }
        if let Some(i) = index("m_TileSpriteIndex") {
            cell.sprite = pptr_id(e, vm, file, sprites.get(i).and_then(Option::as_ref))?;
        }
        if let Some(i) = index("m_TileObjectToInstantiateIndex") {
            cell.object = pptr_id(e, vm, file, objects.get(i).and_then(Option::as_ref))?;
        }
        if let Some(i) = index("m_TileColorIndex") {
            cell.color = colors.get(i).copied().unwrap_or([1.0; 4]);
        }
        if let Some(i) = index("m_TileMatrixIndex") {
            cell.matrix = matrices.get(i).copied().unwrap_or(Mat4::IDENTITY);
        }
        // The collider type occupies the top two bits of the packed flags.
        let all = props::num(props::field(&t, "m_AllTileFlags").or_else(|| props::field(&t, "m_TileFlags"))).unwrap_or(0.0) as i64 as u32;
        cell.flags = (all & 0xf) as i32;
        cell.collider = props::num(props::field(&t, "m_ColliderType")).map_or((all >> 30) as i32, |v| v as i32);
        if cell.object.is_none() && let Some(v) = props::field(&t, "m_ObjectToInstantiate") {
            cell.object = pptr_id(e, vm, file, Some(v))?;
        }
        map.cells.insert(key(pos), cell);
    }
    for entry in ref_array(&f, "m_AnimatedTiles").to_vec() {
        let managed::Value::Struct(pair) = entry else { continue };
        let pos = ivec_field(&pair, "first", IVec3::ZERO);
        let Some(managed::Value::Struct(a)) = props::field(&pair, "second").cloned() else { continue };
        let mut sprites = Vec::new();
        for sprite in ref_array(&a, "m_AnimatedSprites") {
            sprites.push(pptr_id(e, vm, file, Some(sprite))?);
        }
        let number = |n: &str| props::num(props::field(&a, n));
        if let Some(cell) = map.cells.get_mut(&key(pos)).filter(|_| !sprites.is_empty()) {
            cell.animation = Some(animation(
                sprites,
                number("m_AnimationSpeed").unwrap_or(1.0) as f32,
                number("m_AnimationTimeOffset").unwrap_or(0.0),
                number("m_Flags").unwrap_or(0.0) as i32,
            ));
        }
    }
    Ok(map)
}

fn with_map<T>(e: &Engine, vm: &mut Runtime, id: i32, f: impl FnOnce(&mut Map) -> T) -> R<T> {
    if !e.gfx()?.tilemaps.0.contains_key(&id) {
        let map = load_map(e, vm, id)?;
        e.gfx()?.tilemaps.0.entry(id).or_insert(map);
    }
    let mut gfx = e.gfx()?;
    Ok(f(gfx.tilemaps.0.get_mut(&id).ok_or_else(|| host("tilemap state"))?))
}

/// Change cells: derived geometry is rebuilt on its next use.
fn edit<T>(e: &Engine, vm: &mut Runtime, id: i32, f: impl FnOnce(&mut Map) -> T) -> R<T> {
    with_map(e, vm, id, |m| {
        m.quads = None;
        m.outlines = None;
        f(m)
    })
}

fn cell(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3) -> R<Option<Cell>> {
    with_map(e, vm, id, |m| m.cells.get(&key(p)).cloned())
}

/// Grow the bounds to include `p`.
fn include(m: &mut Map, p: IVec3) {
    if m.size.x <= 0 || m.size.y <= 0 || m.size.z <= 0 {
        m.origin = p;
        m.size = IVec3::ONE;
        return;
    }
    let lo = m.origin.min(p);
    let hi = (m.origin + m.size).max(p + IVec3::ONE);
    m.origin = lo;
    m.size = hi - lo;
}

fn used_bounds(m: &Map) -> Option<(IVec3, IVec3)> {
    let mut it = m.cells.iter().filter(|(_, c)| c.tile.is_some()).map(|(k, _)| IVec3::new(k.0, k.1, k.2));
    let first = it.next()?;
    let (lo, hi) = it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
    Some((lo, hi + IVec3::ONE - lo))
}

// ------------------------------------------------------- managed callbacks

/// The player's shared `ITilemap`, bound to `tilemap`.
fn itilemap(e: &Engine, vm: &mut Runtime, tilemap: i32) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.Tilemaps.ITilemap")?;
    if let Ok(create) = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.ITilemap", "CreateInstanceFromTilemap", 1) {
        let wrapper = e.world()?.wrapper(tilemap)?;
        return vm.invoke(create, &[wrapper])?.ok_or_else(|| host("ITilemap.CreateInstanceFromTilemap returned nothing"));
    }
    let create = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.ITilemap", "CreateInstance", 0)?;
    let instance = vm.invoke(create, &[])?.ok_or_else(|| host("ITilemap.CreateInstance returned nothing"))?;
    let set = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.ITilemap", "SetTilemapInstance", 1)?;
    let wrapper = e.world()?.wrapper(tilemap)?;
    vm.invoke(set, &[instance.clone(), wrapper])?;
    Ok(instance)
}

/// Whether `tile` replaces the empty `TileBase` body of `name`.
fn overrides(e: &Engine, vm: &mut Runtime, tile: i32, name: &str, arity: usize) -> R<bool> {
    let ty = e.managed_type(vm, "UnityEngine.Tilemaps.TileBase")?;
    let base = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.TileBase", name, arity)?;
    let receiver = e.world()?.wrapper(tile)?;
    let target = vm.virtual_method(base.clone(), &receiver)?;
    Ok((target.assembly, target.token) != (base.assembly, base.token))
}

fn call_tile(e: &Engine, vm: &mut Runtime, tile: i32, name: &str, args: &[Value]) -> R<Option<Value>> {
    let ty = e.managed_type(vm, "UnityEngine.Tilemaps.TileBase")?;
    let m = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.TileBase", name, args.len())?;
    let receiver = e.world()?.wrapper(tile)?;
    let m = vm.virtual_method(m, &receiver)?;
    let mut all = vec![receiver];
    all.extend_from_slice(args);
    let what = format!("TileBase.{name}");
    crate::native::lifecycle::guarded(e, vm, &what, |vm| vm.invoke(m, &all))
}

fn new_ivec(e: &Engine, vm: &mut Runtime, p: IVec3) -> R<Value> {
    e.layouts.make(vm, "UnityEngine.Vector3Int", &[p.x as f32, p.y as f32, p.z as f32])
}

/// Object reference stored either as a managed object or an instance id.
fn object_arg(e: &Engine, v: &Value) -> R<Option<i32>> {
    let id = match v {
        Value::I32(0) => return Ok(None),
        Value::I32(id) => *id,
        Value::Struct(s) => match s.fields.iter().next() {
            Some((_, inner)) => return object_arg(e, inner),
            None => return Ok(None),
        },
        v => return Ok(e.world()?.try_id(v)),
    };
    Ok(e.world()?.objects.contains_key(&id).then_some(id))
}

/// `TileData` holds objects, their ids, or since 6000.5 `EntityId` structs.
fn tile_object(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Option<i32>> {
    if !matches!(v, Value::Struct(_)) {
        return object_arg(e, v);
    }
    let id = super::entity_ids::decode(vm, v)?;
    Ok(e.world()?.generation_from_instance_id(id))
}

/// Re-read the tile data of `p` from its tile.
fn refresh(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3) -> R<()> {
    let Some(tile) = cell(e, vm, id, p)?.and_then(|c| c.tile) else { return Ok(()) };
    let it = itilemap(e, vm, id)?;
    let pos = new_ivec(e, vm, p)?;
    let Some(data) = call_tile(e, vm, tile, "GetTileDataNoRef", &[pos.clone(), it.clone()])? else { return Ok(()) };
    let get = |vm: &Runtime, n: &str| super::extras::get_field(vm, &data, n);
    let sprite = { let v = get(vm, "m_Sprite")?; tile_object(e, vm, &v)? };
    let color = { let v = get(vm, "m_Color")?; e.layouts.color(vm, &v)? };
    let matrix = { let v = get(vm, "m_Transform")?; e.layouts.mat4(vm, &v)? };
    let object = { let v = get(vm, "m_GameObject")?; tile_object(e, vm, &v)? };
    let flags = get(vm, "m_Flags")?.as_i32()?;
    let collider = get(vm, "m_ColliderType")?.as_i32()?;
    let animation = if overrides(e, vm, tile, "GetTileAnimationData", 3)? {
        match call_tile(e, vm, tile, "GetTileAnimationDataNoRef", &[pos, it])? {
            Some(data) => {
                let list = super::extras::get_field(vm, &data, "m_AnimatedSprites")?;
                let mut sprites = Vec::new();
                if !list.is_null() {
                    for v in vm.array_values(&list)? {
                        sprites.push(e.world()?.try_id(&v));
                    }
                }
                let speed = super::extras::get_field(vm, &data, "m_AnimationSpeed")?.as_f32()?;
                let start = super::extras::get_field(vm, &data, "m_AnimationStartTime")?.as_f32()?;
                // The flags field arrived in Unity 2022.2.
                let flags = super::extras::get_field(vm, &data, "m_Flags").ok().map_or(Ok(0), |v| v.as_i32())?;
                (!sprites.is_empty()).then(|| animation(sprites, speed, f64::from(start), flags))
            }
            None => None,
        }
    } else {
        None
    };
    let retired = edit(e, vm, id, |m| {
        let c = m.cells.get_mut(&key(p))?;
        let kept = c.instance.filter(|_| c.object == object);
        let retired = c.instance.filter(|_| kept.is_none());
        *c = Cell { tile: Some(tile), sprite, color, matrix, object, instance: kept, flags, collider, animation };
        retired
    })?;
    if let Some(instance) = retired {
        remove_instance(e, vm, instance)?;
    }
    if with_map(e, vm, id, |m| m.started)? {
        present::instantiate(e, vm, id, p)?;
    }
    Ok(())
}

fn remove_instance(e: &Engine, vm: &mut Runtime, instance: i32) -> R<()> {
    if e.world()?.objects.contains_key(&instance) {
        crate::native::lifecycle::destroy_explicit(e, vm, instance)?;
    }
    Ok(())
}

/// `tile.RefreshTile(p, ITilemap)`; the default implementation refreshes
/// the cell itself through `ITilemap.RefreshTile`.
fn tile_refresh(e: &Engine, vm: &mut Runtime, id: i32, tile: i32, p: IVec3) -> R<()> {
    let it = itilemap(e, vm, id)?;
    let pos = new_ivec(e, vm, p)?;
    call_tile(e, vm, tile, "RefreshTile", &[pos, it])?;
    Ok(())
}

/// Place one tile without reporting the change to managed listeners.
fn place(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3, tile: Option<i32>) -> R<()> {
    present::start(e, vm, id)?;
    let old = edit(e, vm, id, |m| {
        let old = m.cells.remove(&key(p));
        if let Some(t) = tile {
            m.cells.insert(key(p), Cell { tile: Some(t), ..Cell::default() });
            include(m, p);
        }
        old
    })?;
    if let Some(instance) = old.as_ref().and_then(|c| c.instance) {
        remove_instance(e, vm, instance)?;
    }
    // Clearing refreshes the neighbourhood through the old tile.
    if let Some(t) = tile.or(old.and_then(|c| c.tile)) {
        tile_refresh(e, vm, id, t, p)?;
    }
    if tile.is_some() && with_map(e, vm, id, |m| m.started)? {
        present::start_tile(e, vm, id, p)?;
    }
    Ok(())
}

fn set_tile(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3, tile: Option<i32>) -> R<()> {
    set_tiles(e, vm, id, &[(p, tile)])
}

/// Place tiles, then report all of them in one callback.
fn set_tiles(e: &Engine, vm: &mut Runtime, id: i32, tiles: &[(IVec3, Option<i32>)]) -> R<()> {
    for &(p, tile) in tiles {
        place(e, vm, id, p, tile)?;
    }
    modern::changed(e, vm, id, tiles.iter().map(|t| t.0))
}

fn tile_value(e: &Engine, id: Option<i32>) -> R<Value> {
    Ok(e.world()?.wrapper_opt(id))
}

// -------------------------------------------------------------- bindings

/// `CompressBounds`; the editor preview flag of Unity 6 has no player effect.
fn compress(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    with_map(e, vm, id, |m| {
        let (o, s) = used_bounds(m).unwrap_or((IVec3::ZERO, IVec3::ZERO));
        m.origin = o;
        m.size = s;
    })?;
    Ok(None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> {
        e.world()?.id(&a[0])
    }
    use props::P;
    props::table(vm, e, G, &[
        ("cellSize", "m_CellSize", P::Vec3([1.0, 1.0, 0.0])),
        ("cellGap", "m_CellGap", P::Vec3([0.0; 3])),
        ("cellLayout", "m_CellLayout", P::Int(0)),
        ("cellSwizzle", "m_CellSwizzle", P::Int(0)),
    ]);
    on(vm, e, G, &["Swizzle_Injected"], 3, true, |e, vm, a| {
        let v = e.layouts.vec3(vm, &a[1])?;
        e.layouts.put_vec3(vm, &a[2], swizzle_of(a[0].as_i32()?).apply(v))?;
        Ok(None)
    });
    on(vm, e, G, &["InverseSwizzle_Injected"], 3, true, |e, vm, a| {
        let v = e.layouts.vec3(vm, &a[1])?;
        e.layouts.put_vec3(vm, &a[2], swizzle_of(a[0].as_i32()?).invert(v))?;
        Ok(None)
    });

    // GridLayout reads its governing Grid (a Tilemap reads its parent's).
    on(vm, e, GL, &["get_cellSize_Injected"], 1, false, |e, vm, a| { let l = layout(e, me(e, a)?)?; e.layouts.put_vec3(vm, &a[1], l.cell_size)?; Ok(None) });
    on(vm, e, GL, &["get_cellGap_Injected"], 1, false, |e, vm, a| { let l = layout(e, me(e, a)?)?; e.layouts.put_vec3(vm, &a[1], l.cell_gap)?; Ok(None) });
    on(vm, e, GL, &["get_cellLayout"], 0, false, |e, _, a| Ok(Some(Value::I32(layout(e, me(e, a)?)?.shape as i32))));
    on(vm, e, GL, &["get_cellSwizzle"], 0, false, |e, _, a| Ok(Some(Value::I32(layout(e, me(e, a)?)?.swizzle as i32))));
    on(vm, e, GL, &["GetLayoutCellCenter_Injected"], 1, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        e.layouts.put_vec3(vm, &a[1], l.cell_center())?;
        Ok(None)
    });
    on(vm, e, GL, &["CellToLocal_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        let c = ivec(e, vm, &a[1])?.as_vec3();
        let v = l.cell_to_local(c);
        e.layouts.put_vec3(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, GL, &["CellToLocalInterpolated_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        let c = e.layouts.vec3(vm, &a[1])?;
        let v = l.cell_to_local(c);
        e.layouts.put_vec3(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, GL, &["CellToWorld_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let l = layout(e, id)?;
        let c = ivec(e, vm, &a[1])?.as_vec3();
        let v = world_matrix(e, id)?.transform_point3(l.cell_to_local(c));
        e.layouts.put_vec3(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, GL, &["LocalToCell_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let c = l.cell_at(v).as_ivec3();
        put_ivec(e, vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, GL, &["LocalToCellInterpolated_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let c = l.local_to_cell(v);
        e.layouts.put_vec3(vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, GL, &["WorldToCell_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let l = layout(e, id)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let local = world_matrix(e, id)?.inverse().transform_point3(v);
        put_ivec(e, vm, &a[2], l.cell_at(local).as_ivec3())?;
        Ok(None)
    });
    on(vm, e, GL, &["LocalToWorld_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let w = world_matrix(e, id)?.transform_point3(v);
        e.layouts.put_vec3(vm, &a[2], w)?;
        Ok(None)
    });
    on(vm, e, GL, &["WorldToLocal_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let l = world_matrix(e, id)?.inverse().transform_point3(v);
        e.layouts.put_vec3(vm, &a[2], l)?;
        Ok(None)
    });
    on(vm, e, GL, &["GetBoundsLocal_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        let c = ivec(e, vm, &a[1])?.as_vec3();
        let center = l.cell_to_local(c + l.cell_center());
        put_bounds(e, vm, &a[2], center, l.swizzle.apply(l.cell_size))?;
        Ok(None)
    });
    on(vm, e, GL, &["GetBoundsLocalOriginSize_Injected"], 3, false, |e, vm, a| {
        let l = layout(e, me(e, a)?)?;
        let (origin, size) = (e.layouts.vec3(vm, &a[1])?, e.layouts.vec3(vm, &a[2])?);
        let (lo, hi) = l.bounds(origin, origin + size);
        put_bounds(e, vm, &a[3], (lo + hi) * 0.5, hi - lo)?;
        Ok(None)
    });

    // ---- Tilemap properties ----
    props::table(vm, e, TM, &[
        ("animationFrameRate", "m_AnimationFrameRate", P::Float(1.0)),
        ("color", "m_Color", P::Color([1.0; 4])),
        ("tileAnchor", "m_TileAnchor", P::Vec3([0.5, 0.5, 0.0])),
        ("tileAnchorRatio", "m_TileAnchor", P::Vec3([0.5, 0.5, 0.0])),
        ("orientation", "m_TileOrientation", P::Int(0)),
    ]);
    on(vm, e, TM, &["get_orientationMatrix_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let m = present::orientation(e, id)?;
        e.layouts.put_mat4(vm, &a[1], m)?;
        Ok(None)
    });
    on(vm, e, TM, &["set_orientationMatrix_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let m = e.layouts.mat4(vm, &a[1])?.transpose().to_cols_array();
        props::update_fields(e, id, |f| props::set_field(f, "m_TileOrientationMatrix", managed::Value::Floats(m.iter().map(|v| f64::from(*v) as f32).collect())))?;
        Ok(None)
    });
    on(vm, e, TM, &["get_layoutGrid"], 0, false, |e, vm, a| {
        let g = grid_of(e, me(e, a)?)?;
        tile_value(e, g).map(Some)
    });
    on(vm, e, TM, &["get_origin_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let o = with_map(e, vm, id, |m| m.origin)?; put_ivec(e, vm, &a[1], o)?; Ok(None) });
    on(vm, e, TM, &["get_size_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let s = with_map(e, vm, id, |m| m.size)?; put_ivec(e, vm, &a[1], s)?; Ok(None) });
    on(vm, e, TM, &["set_origin_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let o = ivec(e, vm, &a[1])?; with_map(e, vm, id, |m| m.origin = o)?; Ok(None) });
    on(vm, e, TM, &["set_size_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let s = ivec(e, vm, &a[1])?; with_map(e, vm, id, |m| m.size = s)?; Ok(None) });
    on(vm, e, TM, &["ResizeBounds"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        with_map(e, vm, id, |m| {
            let cells: Vec<IVec3> = m.cells.keys().map(|k| IVec3::new(k.0, k.1, k.2)).collect();
            for p in cells {
                include(m, p);
            }
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["CompressBounds"], 0, false, compress);
    on(vm, e, TM, &["CompressTilemapBounds"], 1, false, compress);
    for (name, frame) in [("get_localBounds_Injected", false), ("get_localFrameBounds_Injected", true)] {
        on(vm, e, TM, &[name], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let l = layout(e, id)?;
            let (o, s) = with_map(e, vm, id, |m| if frame { used_bounds(m).unwrap_or((IVec3::ZERO, IVec3::ZERO)) } else { (m.origin, m.size) })?;
            let (lo, hi) = l.bounds(o.as_vec3(), (o + s).as_vec3());
            put_bounds(e, vm, &a[1], (lo + hi) * 0.5, hi - lo)?;
            Ok(None)
        });
    }

    // ---- Tiles ----
    on(vm, e, TM, &["GetTileAsset_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = cell(e, vm, id, p)?.and_then(|c| c.tile);
        tile_value(e, t).map(Some)
    });
    on(vm, e, TM, &["SetTileAsset_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        set_tile(e, vm, id, p, t)?;
        Ok(None)
    });
    on(vm, e, TM, &["SetTileAssets"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let positions = vm.array_values(&a[1])?;
        let tiles = vm.array_values(&a[2])?;
        let mut list = Vec::with_capacity(tiles.len());
        for (p, t) in positions.iter().zip(&tiles) {
            list.push((ivec(e, vm, p)?, e.world()?.try_id(t)));
        }
        set_tiles(e, vm, id, &list)?;
        Ok(None)
    });
    // Blocks iterate x fastest, then y, then z.
    on(vm, e, TM, &["GetTileAssetsBlock_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (o, d) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?.max(IVec3::ZERO));
        let mut out = Vec::with_capacity((d.x * d.y * d.z) as usize);
        for z in 0..d.z {
            for y in 0..d.y {
                for x in 0..d.x {
                    let t = cell(e, vm, id, o + IVec3::new(x, y, z))?.and_then(|c| c.tile);
                    out.push(tile_value(e, t)?);
                }
            }
        }
        let ty = e.managed_type(vm, "UnityEngine.Tilemaps.TileBase")?;
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    on(vm, e, TM, &["INTERNAL_CALL_SetTileAssetsBlock_Injected", "SetTileAssetsBlock_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let (o, d) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?.max(IVec3::ZERO));
        let tiles = buffers::tiles(e, vm, &a[3])?;
        let mut i = 0;
        let mut list = Vec::with_capacity(tiles.len());
        for z in 0..d.z {
            for y in 0..d.y {
                for x in 0..d.x {
                    let t = tiles.get(i).copied().flatten();
                    list.push((o + IVec3::new(x, y, z), t));
                    i += 1;
                }
            }
        }
        set_tiles(e, vm, id, &list)?;
        Ok(None)
    });
    on(vm, e, TM, &["BoxFillTileAsset_Injected"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        let (sx, sy, ex, ey) = (a[3].as_i32()?, a[4].as_i32()?, a[5].as_i32()?, a[6].as_i32()?);
        let list: Vec<_> = (sy.min(ey)..=sy.max(ey))
            .flat_map(|y| (sx.min(ex)..=sx.max(ex)).map(move |x| (IVec3::new(x, y, p.z), t)))
            .collect();
        set_tiles(e, vm, id, &list)?;
        Ok(None)
    });
    // Replace the 4-connected region of the start cell's tile.
    on(vm, e, TM, &["FloodFillTileAsset_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let start = ivec(e, vm, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        let (target, origin, size) = with_map(e, vm, id, |m| (m.cells.get(&key(start)).and_then(|c| c.tile), m.origin, m.size))?;
        if target == t {
            return Ok(None);
        }
        // Empty regions are bounded by the tilemap bounds.
        let inside = |p: IVec3| p.cmpge(origin).all() && p.cmplt(origin + size).all();
        let mut stack = vec![start];
        let mut seen = std::collections::HashSet::new();
        while let Some(p) = stack.pop() {
            if !seen.insert(key(p)) || (target.is_none() && !inside(p)) {
                continue;
            }
            if cell(e, vm, id, p)?.and_then(|c| c.tile) != target {
                continue;
            }
            set_tile(e, vm, id, p, t)?;
            for d in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y] {
                stack.push(p + d);
            }
            if seen.len() > 1 << 20 {
                return Err(host("Tilemap.FloodFill region exceeds 1048576 cells"));
            }
        }
        Ok(None)
    });
    on(vm, e, TM, &["SwapTileAsset"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (from, to) = { let w = e.world()?; (w.try_id(&a[1]), w.try_id(&a[2])) };
        let hits: Vec<IVec3> = with_map(e, vm, id, |m| m.cells.iter().filter(|(_, c)| c.tile == from).map(|(k, _)| IVec3::new(k.0, k.1, k.2)).collect())?;
        set_tiles(e, vm, id, &hits.into_iter().map(|p| (p, to)).collect::<Vec<_>>())?;
        Ok(None)
    });
    on(vm, e, TM, &["ContainsTileAsset"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let t = e.world()?.try_id(&a[1]);
        Ok(boolean(t.is_some() && with_map(e, vm, id, |m| m.cells.values().any(|c| c.tile == t))?))
    });
    on(vm, e, TM, &["ClearAllTiles"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let cells = edit(e, vm, id, |m| {
            m.origin = IVec3::ZERO;
            m.size = IVec3::ZERO;
            std::mem::take(&mut m.cells)
        })?;
        for instance in cells.values().filter_map(|c| c.instance) {
            remove_instance(e, vm, instance)?;
        }
        modern::changed(e, vm, id, cells.keys().map(|k| IVec3::new(k.0, k.1, k.2)))?;
        Ok(None)
    });
    on(vm, e, TM, &["GetUsedTilesCount"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let n = with_map(e, vm, id, |m| m.cells.values().filter_map(|c| c.tile).collect::<std::collections::BTreeSet<_>>().len())?;
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, TM, &["Internal_GetUsedTilesNonAlloc"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let mut used: Vec<i32> = Vec::new();
        with_map(e, vm, id, |m| for c in m.cells.values() {
            if let Some(t) = c.tile && !used.contains(&t) {
                used.push(t);
            }
        })?;
        let array = a[1].as_object()?;
        let cap = vm.array_values(&a[1])?.len();
        let n = used.len().min(cap);
        for (index, t) in used.into_iter().take(n).enumerate() {
            let v = tile_value(e, Some(t))?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, v)?;
        }
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, TM, &["RefreshTile_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        refresh(e, vm, id, p)?;
        Ok(None)
    });
    on(vm, e, TM, &["RefreshAllTiles"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let cells: Vec<(IVec3, i32)> = with_map(e, vm, id, |m| m.cells.iter().filter_map(|(k, c)| c.tile.map(|t| (IVec3::new(k.0, k.1, k.2), t))).collect())?;
        for (p, t) in cells {
            tile_refresh(e, vm, id, t, p)?;
        }
        Ok(None)
    });

    // ---- Per-cell data ----
    on(vm, e, TM, &["GetSprite_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let s = cell(e, vm, id, p)?.and_then(|c| c.sprite);
        tile_value(e, s).map(Some)
    });
    on(vm, e, TM, &["GetObjectToInstantiate_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let o = cell(e, vm, id, p)?.and_then(|c| c.object);
        tile_value(e, o).map(Some)
    });
    on(vm, e, TM, &["GetInstantiatedObject_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let o = cell(e, vm, id, p)?.and_then(|c| c.instance);
        tile_value(e, o).map(Some)
    });
    on(vm, e, TM, &["GetColor_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let c = cell(e, vm, id, p)?.map_or([0.0; 4], |c| c.color);
        e.layouts.put_color(vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, TM, &["SetColor_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let c = e.layouts.color(vm, &a[2])?;
        edit(e, vm, id, |m| if let Some(cell) = m.cells.get_mut(&key(p)) && cell.flags & LOCK_COLOR == 0 {
            cell.color = c;
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["GetTransformMatrix_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let m = cell(e, vm, id, p)?.map_or(Mat4::IDENTITY, |c| c.matrix);
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    on(vm, e, TM, &["SetTransformMatrix_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let mat = e.layouts.mat4(vm, &a[2])?;
        edit(e, vm, id, |m| if let Some(cell) = m.cells.get_mut(&key(p)) && cell.flags & LOCK_TRANSFORM == 0 {
            cell.matrix = mat;
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["GetTileFlags_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        Ok(Some(Value::I32(cell(e, vm, id, p)?.map_or(0, |c| c.flags))))
    });
    for (name, op) in [("SetTileFlags_Injected", 0), ("AddTileFlags_Injected", 1), ("RemoveTileFlags_Injected", 2)] {
        on(vm, e, TM, &[name], 2, false, move |e, vm, a| {
            let id = me(e, a)?;
            let p = ivec(e, vm, &a[1])?;
            let f = a[2].as_i32()?;
            with_map(e, vm, id, |m| if let Some(c) = m.cells.get_mut(&key(p)) {
                c.flags = match op { 0 => f, 1 => c.flags | f, _ => c.flags & !f };
            })?;
            Ok(None)
        });
    }
    on(vm, e, TM, &["GetColliderType_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        Ok(Some(Value::I32(cell(e, vm, id, p)?.map_or(0, |c| c.collider))))
    });
    on(vm, e, TM, &["SetColliderType_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = a[2].as_i32()?;
        edit(e, vm, id, |m| if let Some(c) = m.cells.get_mut(&key(p)) { c.collider = t })?;
        Ok(None)
    });

    // ---- TilemapRenderer ----
    props::table(vm, e, TR, &[
        ("chunkCullingBounds", "m_ChunkCullingBounds", P::Vec3([0.0; 3])),
        ("detectChunkCullingBounds", "m_DetectChunkCullingBounds", P::Int(0)),
        ("maskInteraction", "m_MaskInteraction", P::Int(0)),
        ("maxChunkCount", "m_MaxChunkCount", P::Int(16)),
        ("maxFrameAge", "m_MaxFrameAge", P::Int(16)),
        ("mode", "m_Mode", P::Int(0)),
        ("sortOrder", "m_SortOrder", P::Int(0)),
    ]);
    on(vm, e, TR, &["get_chunkSize_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let c = props::get_floats(e, id, "m_ChunkSize", &[32.0, 32.0, 32.0])?;
        put_ivec(e, vm, &a[1], IVec3::new(c[0] as i32, c[1] as i32, c[2] as i32))?;
        Ok(None)
    });
    on(vm, e, TR, &["set_chunkSize_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = ivec(e, vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_ChunkSize", managed::Value::Floats(vec![v.x as f32, v.y as f32, v.z as f32])))?;
        Ok(None)
    });
    on(vm, e, TR, &["OnSpriteAtlasRegistered"], 1, false, |e, _, _| {
        e.gfx()?.tilemaps.forget_quads();
        Ok(None)
    });
    modern::install(vm, e);
    buffers::install(vm, e);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_grow_to_include_cells() {
        let mut m = Map::default();
        include(&mut m, IVec3::new(2, 3, 0));
        include(&mut m, IVec3::new(-1, 5, 0));
        assert_eq!((m.origin, m.size), (IVec3::new(-1, 3, 0), IVec3::new(4, 3, 1)));
    }

    #[test]
    fn animations_loop_stop_and_pause() {
        let mut a = animation(vec![Some(1), Some(2), Some(3)], 2.0, 0.0, 0);
        assert_eq!([0.0, 0.6, 1.2, 1.6].map(|t| a.frame(t, 1.0)), [0, 1, 2, 0]);
        a.set_flags(1.0, PAUSE_ANIMATION);
        assert_eq!((a.frame(9.0, 1.0), a.time(9.0)), (2, 1.0));
        a.set_flags(9.0, LOOP_ONCE);
        assert_eq!((a.time(9.0), a.frame(30.0, 1.0)), (1.0, 2));
    }
}
