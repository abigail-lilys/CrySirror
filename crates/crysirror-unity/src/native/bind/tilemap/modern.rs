// SPDX-License-Identifier: MPL-2.0
//! Tilemap calls added in Unity 2020 and later: cell insertion, range and
//! sprite queries, per-tile animation control, `TileChangeData`, and the
//! change callbacks of `Tilemap.tilemapTileChanged` and
//! `tilemapPositionsChanged`.
use super::*;
use crate::native::{bind::physics2d::fill_buffer, lifecycle::guarded, math::{bool_arg, f32_arg}};
use crysirror_dotnet::clr::value::MethodHandle;

fn me(e: &Engine, a: &[Value]) -> R<i32> {
    e.world()?.id(&a[0])
}

/// Move whole columns, rows and layers at or after `at` by `by`; negative
/// counts first drop the cells they cover.
fn shift(cells: BTreeMap<(i32, i32, i32), Cell>, at: IVec3, by: IVec3) -> (BTreeMap<(i32, i32, i32), Cell>, Vec<Cell>) {
    let mut out = BTreeMap::new();
    let mut dropped = Vec::new();
    'cells: for (k, cell) in cells {
        let mut p = IVec3::new(k.0, k.1, k.2);
        for axis in 0..3 {
            if p[axis] < at[axis] || by[axis] == 0 {
                continue;
            }
            if by[axis] < 0 && p[axis] < at[axis] - by[axis] {
                dropped.push(cell);
                continue 'cells;
            }
            p[axis] += by[axis];
        }
        out.insert(key(p), cell);
    }
    (out, dropped)
}

fn animate(e: &Engine, vm: &mut Runtime, a: &[Value], f: impl FnOnce(&mut Animation, f64, f32)) -> R<Option<Value>> {
    let id = me(e, a)?;
    let p = ivec(e, vm, &a[1])?;
    let now = e.clock()?.time;
    let rate = props::get_num(e, id, "m_AnimationFrameRate", 1.0)? as f32;
    with_map(e, vm, id, |m| if let Some(a) = m.cells.get_mut(&key(p)).and_then(|c| c.animation.as_mut()) { f(a, now, rate) })?;
    Ok(None)
}

fn animated<T>(e: &Engine, vm: &mut Runtime, a: &[Value], default: T, f: impl FnOnce(&Animation, f64, f32) -> T) -> R<T> {
    let id = me(e, a)?;
    let p = ivec(e, vm, &a[1])?;
    let now = e.clock()?.time;
    let rate = props::get_num(e, id, "m_AnimationFrameRate", 1.0)? as f32;
    Ok(cell(e, vm, id, p)?.and_then(|c| c.animation).map_or(default, |a| f(&a, now, rate)))
}

/// `SetTile(TileChangeData, ignoreLockFlags)`.
fn change(e: &Engine, vm: &mut Runtime, id: i32, data: &Value, ignore_locks: bool) -> R<IVec3> {
    let get = |vm: &Runtime, n: &str| super::super::extras::get_field(vm, data, n);
    let p = { let v = get(vm, "m_Position")?; ivec(e, vm, &v)? };
    let tile = { let v = get(vm, "m_TileAsset")?; object_arg(e, &v)? };
    let color = { let v = get(vm, "m_Color")?; e.layouts.color(vm, &v)? };
    let matrix = { let v = get(vm, "m_Transform")?; e.layouts.mat4(vm, &v)? };
    put(e, vm, id, p, tile, color, matrix, ignore_locks)?;
    Ok(p)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn put(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3, tile: Option<i32>, color: [f32; 4], matrix: Mat4, ignore_locks: bool) -> R<()> {
    place(e, vm, id, p, tile)?;
    edit(e, vm, id, |m| if let Some(c) = m.cells.get_mut(&key(p)) {
        if ignore_locks || c.flags & LOCK_COLOR == 0 {
            c.color = color;
        }
        if ignore_locks || c.flags & LOCK_TRANSFORM == 0 {
            c.matrix = matrix;
        }
    })
}

/// Positions from `start` to `end`, both included, x fastest.
pub(super) fn range(map: &Map, start: IVec3, end: IVec3) -> Vec<(IVec3, i32)> {
    let order = |p: IVec3| (p.z, p.y, p.x);
    let (lo, hi) = if order(start) <= order(end) { (start, end) } else { (end, start) };
    let mut out: Vec<(IVec3, i32)> = map.cells.iter()
        .filter_map(|(k, c)| c.tile.map(|t| (IVec3::new(k.0, k.1, k.2), t)))
        .filter(|(p, _)| order(lo) <= order(*p) && order(*p) <= order(hi))
        .collect();
    out.sort_by_key(|(p, _)| order(*p));
    out
}

pub(super) fn used_sprites(map: &Map) -> Vec<i32> {
    let mut used = std::collections::BTreeSet::new();
    map.cells.values().filter_map(|c| c.sprite).filter(|s| used.insert(*s)).collect()
}

/// Whether anyone listens to the named change event.
fn listening(e: &Engine, vm: &mut Runtime, question: &str) -> R<bool> {
    let ty = e.managed_type(vm, TM)?;
    let Ok(method) = vm.find_method(ty.assembly, TM, question, 0) else { return Ok(false) };
    Ok(match vm.invoke(method, &[])? { Some(v) => bool_arg(&v)?, None => false })
}

/// Report changed cells to `tilemapTileChanged` and `tilemapPositionsChanged`.
pub(super) fn changed(e: &Engine, vm: &mut Runtime, id: i32, positions: impl Iterator<Item = IVec3>) -> R<()> {
    if e.unity_version.split('.').next().and_then(|y| y.parse::<u32>().ok()).is_none_or(|y| y < 2019) {
        return Ok(());
    }
    let positions: Vec<IVec3> = positions.collect();
    if positions.is_empty() {
        return Ok(());
    }
    if listening(e, vm, "HasPositionsChangedCallback")? {
        let bytes: Vec<u8> = positions.iter().flat_map(|p| p.to_array()).flat_map(i32::to_le_bytes).collect();
        let storage = vm.allocate_domain_storage(bytes.len(), 16)?;
        let result = vm.write_native(storage, &bytes).and_then(|()| {
            notify(e, vm, id, "DoPositionsChangedCallback", &[Value::I32(positions.len() as i32), Value::NativeInt(storage as isize)])
        });
        vm.release_domain_storage(storage)?;
        result?;
    }
    if listening(e, vm, "HasSyncTileCallback")? {
        let wrapper = e.world()?.wrapper(id)?;
        let ty = e.managed_type(vm, TM)?;
        let buffered = match vm.find_method(ty.assembly, TM, "get_bufferSyncTile", 0) {
            Ok(get) => match vm.invoke(get, &[wrapper])? { Some(v) => bool_arg(&v)?, None => false },
            Err(_) => false,
        };
        with_map(e, vm, id, |m| m.pending.extend(positions))?;
        if !buffered {
            flush(e, vm, id)?;
        }
    }
    Ok(())
}

fn notify(e: &Engine, vm: &mut Runtime, id: i32, name: &str, args: &[Value]) -> R<()> {
    let ty = e.managed_type(vm, TM)?;
    let method: MethodHandle = vm.find_method(ty.assembly, TM, name, args.len())?;
    let mut all = vec![e.world()?.wrapper(id)?];
    all.extend_from_slice(args);
    guarded(e, vm, &format!("Tilemap.{name}"), |vm| vm.invoke(method, &all)).map(|_| ())
}

fn flush(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let pending = with_map(e, vm, id, |m| std::mem::take(&mut m.pending))?;
    if pending.is_empty() {
        return Ok(());
    }
    const SYNC: &str = "UnityEngine.Tilemaps.Tilemap+SyncTile";
    let mut list = Vec::with_capacity(pending.len());
    for p in pending {
        let c = cell(e, vm, id, p)?.unwrap_or_default();
        let position = new_ivec(e, vm, p)?;
        let tile = tile_value(e, c.tile)?;
        let color = e.layouts.make(vm, "UnityEngine.Color", &c.color)?;
        let matrix = e.layouts.make(vm, "UnityEngine.Matrix4x4", &c.matrix.to_cols_array())?;
        let data = super::super::text::make_struct(e, vm, "UnityEngine.Tilemaps.TileData", &[
            ("m_Sprite", Value::I32(c.sprite.unwrap_or(0))),
            ("m_Color", color),
            ("m_Transform", matrix),
            ("m_GameObject", Value::I32(c.object.unwrap_or(0))),
            ("m_Flags", Value::I32(c.flags)),
            ("m_ColliderType", Value::I32(c.collider)),
        ])?;
        list.push(super::super::text::make_struct(e, vm, SYNC, &[("m_Position", position), ("m_Tile", tile), ("m_TileData", data)])?);
    }
    let ty = e.managed_type(vm, SYNC)?;
    let array = Value::Object(vm.new_array(ty, list)?);
    notify(e, vm, id, "DoSyncTileCallback", &[array])
}

fn refresh_tiles(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = me(e, a)?;
    let count = usize::try_from(a[2].as_i32()?).map_err(|_| host("Tilemap.RefreshTiles: negative count"))?;
    let bytes = vm.read_native(a[1].as_native_int()? as usize, count * 12)?;
    for p in bytes.chunks_exact(12) {
        let at = |i: usize| i32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
        refresh(e, vm, id, IVec3::new(at(0), at(4), at(8)))?;
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, sign) in [("InsertCells_Injected", 1), ("DeleteCells_Injected", -1)] {
        on(vm, e, TM, &[name], 4, false, move |e, vm, a| {
            let id = me(e, a)?;
            let at = ivec(e, vm, &a[1])?;
            let by = IVec3::new(a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?).max(IVec3::ZERO) * sign;
            let dropped = edit(e, vm, id, |m| {
                let (cells, dropped) = shift(std::mem::take(&mut m.cells), at, by);
                m.cells = cells;
                if let Some((origin, size)) = used_bounds(m) {
                    let end = (m.origin + m.size).max(origin + size);
                    m.origin = m.origin.min(origin);
                    m.size = end - m.origin;
                }
                dropped
            })?;
            for instance in dropped.iter().filter_map(|c| c.instance) {
                remove_instance(e, vm, instance)?;
            }
            Ok(None)
        });
    }
    on(vm, e, TM, &["GetTileAssetsBlockNonAlloc_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let (o, d) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?.max(IVec3::ZERO));
        let capacity = if a[3].is_null() { 0 } else { vm.array_values(&a[3])?.len() };
        let tiles: Vec<Option<i32>> = with_map(e, vm, id, |m| {
            (0..d.z).flat_map(|z| (0..d.y).flat_map(move |y| (0..d.x).map(move |x| o + IVec3::new(x, y, z))))
                .take(capacity)
                .map(|p| m.cells.get(&key(p)).and_then(|c| c.tile))
                .collect()
        })?;
        let values = tiles.into_iter().map(|t| tile_value(e, t)).collect::<R<Vec<_>>>()?;
        fill_buffer(vm, &a[3], values)
    });
    on(vm, e, TM, &["GetTilesRangeCount_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (start, end) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?);
        Ok(Some(Value::I32(with_map(e, vm, id, |m| range(m, start, end).len())? as i32)))
    });
    on(vm, e, TM, &["GetTileAssetsRangeNonAlloc_Injected"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let (start, end) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?);
        let found = with_map(e, vm, id, |m| range(m, start, end))?;
        let mut positions = Vec::with_capacity(found.len());
        let mut tiles = Vec::with_capacity(found.len());
        for (p, t) in found {
            positions.push(new_ivec(e, vm, p)?);
            tiles.push(tile_value(e, Some(t))?);
        }
        let stored = fill_buffer(vm, &a[3], positions)?;
        let tiles = fill_buffer(vm, &a[4], tiles)?;
        let count = |v: Option<Value>| v.map_or(Ok(0), |v| v.as_i32());
        Ok(Some(Value::I32(count(stored)?.min(count(tiles)?))))
    });
    on(vm, e, TM, &["GetUsedSpritesCount"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        Ok(Some(Value::I32(with_map(e, vm, id, |m| used_sprites(m).len())? as i32)))
    });
    on(vm, e, TM, &["Internal_GetUsedSpritesNonAlloc"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let used = with_map(e, vm, id, |m| used_sprites(m))?;
        let values = used.into_iter().map(|s| tile_value(e, Some(s))).collect::<R<Vec<_>>>()?;
        fill_buffer(vm, &a[1], values)
    });
    // 6000.6 also says whether to drop repeated positions, which only cost
    // a second refresh here.
    for arity in [2, 3] {
        on(vm, e, TM, &["RefreshTilesNative"], arity, false, refresh_tiles);
    }
    on(vm, e, TM, &["SetTile_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let locks = bool_arg(&a[2])?;
        let data = crate::native::math::deref(vm, &a[1])?;
        let p = change(e, vm, id, &data, locks)?;
        changed(e, vm, id, std::iter::once(p))?;
        Ok(None)
    });
    on(vm, e, TM, &["SetTiles"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let locks = bool_arg(&a[2])?;
        let mut positions = Vec::new();
        for data in vm.array_values(&a[1])? {
            positions.push(change(e, vm, id, &data, locks)?);
        }
        changed(e, vm, id, positions.into_iter())?;
        Ok(None)
    });
    on(vm, e, TM, &["SendAndClearSyncTileBuffer"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        flush(e, vm, id)?;
        Ok(None)
    });

    // ---- Per-tile animation ----
    on(vm, e, TM, &["GetAnimationFrameCount_Injected"], 1, false, |e, vm, a| {
        animated(e, vm, a, 0, |a, _, _| a.sprites.len() as i32).map(|n| Some(Value::I32(n)))
    });
    on(vm, e, TM, &["GetAnimationFrame_Injected"], 1, false, |e, vm, a| {
        animated(e, vm, a, 0, |a, now, rate| a.frame(now, rate) as i32).map(|n| Some(Value::I32(n)))
    });
    on(vm, e, TM, &["GetAnimationTime_Injected"], 1, false, |e, vm, a| {
        animated(e, vm, a, 0.0, |a, now, _| a.time(now) as f32).map(|t| Some(Value::F32(t)))
    });
    on(vm, e, TM, &["GetTileAnimationFlags_Injected"], 1, false, |e, vm, a| {
        animated(e, vm, a, 0, |a, _, _| a.flags).map(|f| Some(Value::I32(f)))
    });
    on(vm, e, TM, &["SetAnimationFrame_Injected"], 2, false, |e, vm, a| {
        let frame = f64::from(a[2].as_i32()?);
        animate(e, vm, a, |a, now, rate| {
            let speed = f64::from(a.speed * rate);
            // Aim inside the frame so rounding cannot fall to the previous one.
            a.set_time(now, if speed == 0.0 { 0.0 } else { (frame + 1e-3) / speed });
        })
    });
    on(vm, e, TM, &["SetAnimationTime_Injected"], 2, false, |e, vm, a| {
        let time = f64::from(f32_arg(&a[2])?);
        animate(e, vm, a, |a, now, _| a.set_time(now, time))
    });
    for (name, op) in [("SetTileAnimationFlags_Injected", 0), ("AddTileAnimationFlags_Injected", 1), ("RemoveTileAnimationFlags_Injected", 2)] {
        on(vm, e, TM, &[name], 2, false, move |e, vm, a| {
            let f = a[2].as_i32()?;
            animate(e, vm, a, |a, now, _| a.set_flags(now, match op { 0 => f, 1 => a.flags | f, _ => a.flags & !f }))
        });
    }
    on(vm, e, "UnityEngine.Tilemaps.TilemapCollider2D", &["ProcessTilemapChanges"], 0, false, |e, vm, _| {
        present::refresh_collision(e, vm)?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserted_and_deleted_columns_move_later_cells() {
        let cells: BTreeMap<_, _> = (0..4).map(|x| ((x, 0, 0), Cell { tile: Some(x), ..Cell::default() })).collect();
        let xs = |m: &BTreeMap<(i32, i32, i32), Cell>| m.iter().map(|(k, c)| (k.0, c.tile.unwrap())).collect::<Vec<_>>();
        let (wide, gone) = shift(cells, IVec3::new(2, 0, 0), IVec3::new(3, 0, 0));
        assert_eq!((xs(&wide), gone.len()), (vec![(0, 0), (1, 1), (5, 2), (6, 3)], 0));
        let (narrow, gone) = shift(wide, IVec3::new(1, 0, 0), IVec3::new(-4, 0, 0));
        assert_eq!((xs(&narrow), gone.len()), (vec![(0, 0), (1, 2), (2, 3)], 1));
    }
}
