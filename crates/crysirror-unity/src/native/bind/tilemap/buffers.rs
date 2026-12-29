// SPDX-License-Identifier: MPL-2.0
//! `TilemapBuffer` calls of Unity 6000.6: tiles, sprites and positions in
//! native memory which the caller releases, and tiles read as entity ids.
use super::{*, modern::{range, used_sprites}};
use crate::native::{bind::{collections, entity_ids, physics::member}, math::{bool_arg, deref}};

const BUFFER: &str = "UnityEngine.Tilemaps.Tilemap+TilemapBuffer";
const PERSISTENT: i32 = 4;

fn length(v: i32) -> R<usize> {
    usize::try_from(v).map_err(|_| host("negative tilemap buffer length"))
}

fn ints(bytes: &[u8]) -> Vec<i32> {
    bytes.chunks_exact(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

fn positions(vm: &mut Runtime, address: &Value, count: usize) -> R<Vec<IVec3>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let size = count.checked_mul(12).ok_or_else(|| host("tilemap position buffer size"))?;
    let bytes = vm.read_native(address.as_native_int()? as usize, size)?;
    Ok(ints(&bytes).chunks_exact(3).map(IVec3::from_slice).collect())
}

fn floats(vm: &mut Runtime, address: &Value, count: usize) -> R<Vec<f32>> {
    let size = count.checked_mul(4).ok_or_else(|| host("tilemap value buffer size"))?;
    let bytes = vm.read_native(address.as_native_int()? as usize, size)?;
    Ok(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}

/// Entity ids as this release stores them; an empty cell is zero.
fn id_bytes(e: &Engine, vm: &mut Runtime, ids: &[Option<i32>]) -> R<Vec<u8>> {
    let stride = entity_ids::stride(e, vm)?;
    let mut bytes = vec![0; ids.len() * stride];
    for (slot, id) in bytes.chunks_exact_mut(stride).zip(ids) {
        slot[..4].copy_from_slice(&id.unwrap_or(0).to_le_bytes());
    }
    Ok(bytes)
}

/// Copy `bytes` to a new block of `allocator` and describe it.
fn buffer(e: &Engine, vm: &mut Runtime, bytes: &[u8], length: usize, allocator: i32) -> R<Value> {
    let block = collections::malloc(e, vm, &[Value::I64(bytes.len() as i64), Value::I32(16), Value::I32(allocator)])?;
    let address = match block {
        Some(Value::NativeInt(address)) if address != 0 => address,
        _ => return Err(host(format!("tilemap buffer with allocator {allocator}"))),
    };
    vm.write_native(address as usize, bytes)?;
    if allocator == PERSISTENT {
        // `Dispose` releases it through the tracked allocator.
        collections::track(e, address as usize)?;
    }
    let mut image = (address as i64).to_le_bytes().to_vec();
    image.extend((length as i32).to_le_bytes());
    image.extend(allocator.to_le_bytes());
    let ty = e.managed_type(vm, BUFFER)?;
    Ok(vm.native_value_from_image(&ty, &image)?)
}

fn id_buffer(e: &Engine, vm: &mut Runtime, ids: &[Option<i32>], allocator: i32) -> R<Value> {
    let bytes = id_bytes(e, vm, ids)?;
    buffer(e, vm, &bytes, ids.len(), allocator)
}

/// The tiles of a managed array or of a `TilemapBuffer`.
pub(super) fn tiles(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec<Option<i32>>> {
    let v = deref(vm, v)?;
    if !matches!(v, Value::Struct(_)) {
        let values = vm.array_values(&v)?;
        let w = e.world()?;
        return Ok(values.iter().map(|v| w.try_id(v)).collect());
    }
    let count = length(member(vm, &v, "m_Length")?.as_i32()?)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let address = member(vm, &v, "m_Buffer")?.as_native_int()? as usize;
    let stride = entity_ids::stride(e, vm)?;
    let size = count.checked_mul(stride).ok_or_else(|| host("tilemap tile buffer size"))?;
    let bytes = vm.read_native(address, size)?;
    Ok(bytes.chunks_exact(stride).map(|b| Some(i32::from_le_bytes([b[0], b[1], b[2], b[3]])).filter(|id| *id != 0)).collect())
}

/// The allocator operand, or the one a `MemoryLabel` names.
fn allocator(vm: &mut Runtime, v: &Value) -> R<i32> {
    match deref(vm, v)? {
        label @ Value::Struct(_) => member(vm, &label, "allocator")?.as_i32(),
        v => v.as_i32(),
    }
}

fn block(o: IVec3, d: IVec3) -> impl Iterator<Item = IVec3> {
    (0..d.z).flat_map(move |z| (0..d.y).flat_map(move |y| (0..d.x).map(move |x| o + IVec3::new(x, y, z))))
}

fn tiles_at(e: &Engine, vm: &mut Runtime, id: i32, cells: impl Iterator<Item = IVec3>) -> R<Vec<Option<i32>>> {
    with_map(e, vm, id, |m| cells.map(|p| m.cells.get(&key(p)).and_then(|c| c.tile)).collect())
}

fn used_tiles(m: &Map) -> Vec<i32> {
    let mut seen = std::collections::BTreeSet::new();
    m.cells.values().filter_map(|c| c.tile).filter(|t| seen.insert(*t)).collect()
}

/// `GetTilemapHandle` gives out the instance id.
fn map_id(e: &Engine, v: &Value, by_handle: bool) -> R<i32> {
    if !by_handle {
        return e.world()?.id(v);
    }
    let id = i32::try_from(v.as_native_int()?).map_err(|_| host("invalid tilemap handle"))?;
    e.world()?.obj(id)?;
    Ok(id)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, arity) in [("Internal_GetTiles", 4usize), ("Internal_GetTiles_MemoryLabel", 3)] {
        on(vm, e, TM, &[name], arity, false, |e, vm, a| {
            let id = map_id(e, &a[0], false)?;
            let (o, d) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?.max(IVec3::ZERO));
            let allocator = allocator(vm, &a[3])?;
            let tiles = tiles_at(e, vm, id, block(o, d))?;
            id_buffer(e, vm, &tiles, allocator).map(Some)
        });
    }
    for (name, arity) in [("Internal_GetTilePositions", 7usize), ("Internal_GetTilePositions_MemoryLabel", 6)] {
        on(vm, e, TM, &[name], arity, false, |e, vm, a| {
            let id = map_id(e, &a[0], false)?;
            let (start, end) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?);
            let within = a[5].as_i32()? != 0;
            let allocator = allocator(vm, &a[6])?;
            // The caller passes `BoundsInt.max` as the end. Whether the
            // original's unfiltered range includes that cell is not verified;
            // it is read as in `GetTilesRangeNonAlloc`.
            let mut found = with_map(e, vm, id, |m| range(m, start, end))?;
            if within {
                found.retain(|(p, _)| p.cmpge(start).all() && p.cmplt(end).all());
            }
            let cells: Vec<u8> = found.iter().flat_map(|(p, _)| p.to_array()).flat_map(i32::to_le_bytes).collect();
            let tiles: Vec<Option<i32>> = found.iter().map(|(_, t)| Some(*t)).collect();
            let cells = buffer(e, vm, &cells, found.len(), allocator)?;
            vm.write_byref(crate::native::math::byref(&a[3])?, cells)?;
            let tiles = id_buffer(e, vm, &tiles, allocator)?;
            vm.write_byref(crate::native::math::byref(&a[4])?, tiles)?;
            Ok(Some(Value::I32(found.len() as i32)))
        });
    }
    for (name, arity, list) in [
        ("Internal_GetUsedTiles", 2usize, used_tiles as fn(&Map) -> Vec<i32>),
        ("Internal_GetUsedTiles_MemoryLabel", 1, used_tiles),
        ("Internal_GetUsedSprites", 2, used_sprites),
        ("Internal_GetUsedSprites_MemoryLabel", 1, used_sprites),
    ] {
        on(vm, e, TM, &[name], arity, false, move |e, vm, a| {
            let id = map_id(e, &a[0], false)?;
            let allocator = allocator(vm, &a[1])?;
            let used: Vec<Option<i32>> = with_map(e, vm, id, |m| list(m))?.into_iter().map(Some).collect();
            id_buffer(e, vm, &used, allocator).map(Some)
        });
    }
    on(vm, e, TM, &["Internal_SetTileAssets"], 2, false, |e, vm, a| {
        let id = map_id(e, &a[0], false)?;
        let tiles = tiles(e, vm, &a[2])?;
        let cells = positions(vm, &a[1], tiles.len())?;
        let list: Vec<_> = cells.into_iter().zip(tiles).collect();
        set_tiles(e, vm, id, &list)?;
        Ok(None)
    });
    on(vm, e, TM, &["Internal_SetTileChangeDataArray"], 5, false, |e, vm, a| {
        let id = map_id(e, &a[0], false)?;
        let ignore_locks = bool_arg(&a[5])?;
        let tiles = tiles(e, vm, &a[2])?;
        let cells = positions(vm, &a[1], tiles.len())?;
        let colors = floats(vm, &a[3], tiles.len() * 4)?;
        let matrices = floats(vm, &a[4], tiles.len() * 16)?;
        for (i, (p, tile)) in cells.iter().zip(tiles).enumerate() {
            let color = std::array::from_fn(|k| colors[i * 4 + k]);
            let matrix = Mat4::from_cols_slice(&matrices[i * 16..][..16]);
            modern::put(e, vm, id, *p, tile, color, matrix, ignore_locks)?;
        }
        modern::changed(e, vm, id, cells.into_iter())?;
        Ok(None)
    });
    on(vm, e, TM, &["GetTilemapHandle"], 0, false, |e, _, a| Ok(Some(Value::NativeInt(map_id(e, &a[0], false)? as isize))));
    for (name, by_handle) in [("GetTileEntityId", false), ("GetTileEntityIdFromHandle", true)] {
        on(vm, e, TM, &[name], if by_handle { 2 } else { 1 }, by_handle, move |e, vm, a| {
            let id = map_id(e, &a[0], by_handle)?;
            let p = ivec(e, vm, &a[1])?;
            Ok(Some(Value::I32(cell(e, vm, id, p)?.and_then(|c| c.tile).unwrap_or(0))))
        });
    }
    // The managed overloads taking native arrays call these.
    for (name, by_handle) in [("GetTileEntityIdsFromOffsets", false), ("GetTileEntityIdsFromOffsetsAndHandle", true)] {
        on(vm, e, TM, &[name], if by_handle { 5 } else { 4 }, by_handle, move |e, vm, a| {
            let id = map_id(e, &a[0], by_handle)?;
            let p = ivec(e, vm, &a[1])?;
            let count = length(a[4].as_i32()?)?;
            let offsets = positions(vm, &a[2], count)?;
            write_ids(e, vm, id, offsets.into_iter().map(|o| p + o), &a[3])
        });
    }
    for (name, by_handle) in [("GetTileEntityIdsFromBlockOffset", false), ("GetTileEntityIdsFromBlockOffsetAndHandle", true)] {
        on(vm, e, TM, &[name], if by_handle { 5 } else { 4 }, by_handle, move |e, vm, a| {
            let id = map_id(e, &a[0], by_handle)?;
            let p = ivec(e, vm, &a[1])?;
            let ty = e.managed_type(vm, "UnityEngine.BoundsInt")?;
            let bounds = deref(vm, &a[2])?;
            let bounds = ints(&vm.native_value_image(&ty, &bounds)?);
            let [x, y, z, w, h, d] = bounds[..] else { return Err(host("BoundsInt layout")) };
            let count = length(a[4].as_i32()?)?;
            let cells = block(p + IVec3::new(x, y, z), IVec3::new(w, h, d).max(IVec3::ZERO)).take(count);
            write_ids(e, vm, id, cells, &a[3])
        });
    }
}

fn write_ids(e: &Engine, vm: &mut Runtime, id: i32, cells: impl Iterator<Item = IVec3>, out: &Value) -> R<Option<Value>> {
    let tiles = tiles_at(e, vm, id, cells)?;
    if !tiles.is_empty() {
        let bytes = id_bytes(e, vm, &tiles)?;
        vm.write_native(out.as_native_int()? as usize, &bytes)?;
    }
    Ok(None)
}
