// SPDX-License-Identifier: MPL-2.0
//! CPU-backed tiled textures. Allocate pages only as populated; flatten
//! a requested mip only for a consumer that requires contiguous RGBA.
use super::*;
use std::collections::HashMap;
const T2: &str = "UnityEngine.Texture2D";
const SPARSE: &str = "UnityEngine.SparseTexture";
const TILE: usize = 128;
type Key = (usize, usize, usize);
struct Pages {
    width: usize,
    height: usize,
    levels: usize,
    format: i32,
    tiles: HashMap<Key, Vec<u8>>,
}
impl Pages {
    fn new(w: i32, h: i32, levels: i32, format: i32) -> R<Self> {
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err(host("invalid SparseTexture size"));
        }
        let full = w.max(h).ilog2() as i32 + 1;
        let levels = if levels == -1 { full } else { levels };
        if !(1..=full).contains(&levels) {
            return Err(host("invalid SparseTexture mip count"));
        }
        crate::unity6::encoded_size(format, TILE as u32, TILE as u32).map_err(anyhow_err)?;
        Ok(Self {
            width: w as usize,
            height: h as usize,
            levels: levels as usize,
            format,
            tiles: HashMap::new(),
        })
    }
    fn size(&self, m: usize) -> R<(usize, usize)> {
        if m >= self.levels {
            return Err(host("SparseTexture mip index"));
        }
        Ok(((self.width >> m).max(1), (self.height >> m).max(1)))
    }
    fn check(&self, (x, y, m): Key) -> R<()> {
        let (w, h) = self.size(m)?;
        if x >= w.div_ceil(TILE) || y >= h.div_ceil(TILE) {
            return Err(host("SparseTexture tile coordinate"));
        }
        Ok(())
    }
    fn write(&mut self, key: Key, rgba: Option<Vec<u8>>) -> R<()> {
        self.check(key)?;
        if let Some(data) = rgba {
            if data.len() != 4 * TILE * TILE {
                return Err(host("SparseTexture requires one complete page"));
            }
            self.tiles.insert(key, data);
        } else {
            self.tiles.remove(&key);
        }
        Ok(())
    }
    fn flatten(&self, m: usize, revision: u64) -> R<Pixels> {
        let (w, h) = self.size(m)?;
        let mut rgba = Vec::new();
        let len = w * h * 4;
        rgba.try_reserve_exact(len)
            .map_err(|_| host("sparse mip allocation failed"))?;
        rgba.resize(len, 0);
        for (&(x, y, level), page) in &self.tiles {
            if level != m {
                continue;
            }
            let x = x * TILE;
            let y = y * TILE;
            let bytes = (w - x).min(TILE) * 4;
            for row in 0..(h - y).min(TILE) {
                let offset = ((h - 1 - y - row) * w + x) * 4;
                rgba[offset..offset + bytes]
                    .copy_from_slice(&page[row * TILE * 4..row * TILE * 4 + bytes]);
            }
        }
        Ok(Pixels {
            width: w as u32,
            height: h as u32,
            rgba: rgba.into(),
            revision,
        })
    }
}
#[derive(Default)]
pub(crate) struct State {
    sparse: HashMap<i32, Pages>,
    mapped: HashMap<i32, (usize, usize)>,
    aliases: HashMap<i32, i32>,
    handles: HashMap<isize, i32>,
    next: isize,
}
impl State {
    pub(crate) fn unmap(&mut self, vm: &mut Runtime, id: i32) -> R<()> {
        if let Some((ptr, _)) = self.mapped.remove(&id) {
            vm.release_domain_storage(ptr)?;
        }
        Ok(())
    }
    pub(crate) fn remove(&mut self, vm: &mut Runtime, id: i32) -> R<()> {
        self.unmap(vm, id)?;
        self.sparse.remove(&id);
        self.aliases
            .retain(|&alias, source| alias != id && *source != id);
        self.handles.retain(|_, i| *i != id);
        Ok(())
    }
    pub(crate) fn resolve(&self, id: i32) -> i32 {
        self.aliases.get(&id).copied().unwrap_or(id)
    }
    pub(super) fn is_sparse(&self, id: i32) -> bool {
        self.sparse.contains_key(&id)
    }
    fn handle(&mut self, id: i32) -> R<isize> {
        let id = self.resolve(id);
        if let Some((&key, _)) = self.handles.iter().find(|(_, v)| **v == id) {
            return Ok(key);
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| host("texture handle space exhausted"))?;
        self.handles.insert(self.next, id);
        Ok(self.next)
    }
}
pub(crate) fn handle(e: &Engine, obj: &Value) -> R<Value> {
    let id = e.world()?.id(obj)?;
    Ok(Value::NativeInt(e.gfx()?.pages.handle(id)?))
}
pub(crate) fn resolve(e: &Engine, id: i32) -> R<i32> {
    Ok(e.gfx()?.pages.resolve(id))
}
pub(super) fn sparse(e: &Engine, id: i32, mip: i32) -> R<Option<Pixels>> {
    let mut g = e.gfx()?;
    if !g.pages.sparse.contains_key(&id) {
        return Ok(None);
    }
    let rev = g.revision();
    let p = g.pages.sparse[&id].flatten(mip as usize, rev)?;
    if mip == 0 {
        g.textures.insert(id, p.clone());
    }
    Ok(Some(p))
}
pub(super) fn source_for(e: &Engine, key: isize) -> R<i32> {
    e.gfx()?.pages.handles.get(&key).copied()
        .ok_or_else(|| host("unrecognized external texture token"))
}
fn external(e: &Engine, vm: &mut Runtime, id: i32, key: isize) -> R<()> {
    let source = source_for(e, key)?;
    let class = e.world()?.obj(id)?.class;
    if class != e.world()?.obj(source)?.class {
        return Err(host("external texture dimension mismatch"));
    }
    if class == volume::CLASS {
        for key in ["m_Depth", "m_MipCount"] {
            if props::get_num(e, id, key, -1.)? != props::get_num(e, source, key, -1.)? {
                return Err(host(format!("incompatible external volume {key}")));
            }
        }
    }
    if texture_size(e, id)? != texture_size(e, source)?
        || props::get_num(e, id, "m_TextureFormat", 4.)?
            != props::get_num(e, source, "m_TextureFormat", 4.)?
    {
        return Err(host("incompatible external texture"));
    }
    let mut g = e.gfx()?;
    if source == id {
        return Ok(());
    }
    if g.pages.aliases.contains_key(&source) {
        return Err(host("external texture is itself an alias"));
    }
    g.pages.unmap(vm, id)?;
    g.textures.remove(&id);
    g.mip_chains.remove(&id);
    g.texture_edits.remove(&id);
    // A wrapper no longer owns its former storage. Any other wrappers
    // pointing to it follow the current storage, never a chain of aliases.
    for backing in g.pages.aliases.values_mut() {
        if *backing == id { *backing = source; }
    }
    g.pages.handles.retain(|_, backing| *backing != id);
    g.volumes.remove(&id);
    g.pages.aliases.insert(id, source);
    Ok(())
}
pub(super) fn attach(e: &Engine, vm: &mut Runtime, id: i32, key: &Value) -> R<()> {
    let key = key.as_native_int()?;
    if key != 0 {
        external(e, vm, id, key)?
    }
    Ok(())
}
pub(super) fn mapped(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Vec<u8>>> {
    let view = e.gfx()?.pages.mapped.get(&id).copied();
    view.map(|(p, len)| vm.read_native(p, len)).transpose()
}
/// Take what the guest wrote through a volume's mapped memory.
pub(super) fn sync(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if let Some(bytes) = mapped(e, vm, id)?
        && let Some(v) = e.gfx()?.volumes.get_mut(&id)
    {
        v.set_raw(&bytes)?;
    }
    Ok(())
}
/// Show other writes to a volume through its mapped memory.
pub(super) fn refresh(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let (address, bytes) = {
        let g = e.gfx()?;
        let Some(&(address, _)) = g.pages.mapped.get(&id) else { return Ok(()) };
        let Some(v) = g.volumes.get(&id) else { return Ok(()) };
        (address, v.raw()?)
    };
    vm.write_native(address, &bytes)
}
pub(super) fn flush(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if let Some(bytes) = mapped(e, vm, id)? {
        if !mips::stage_raw(e, id, bytes)? {
            return Err(host("Texture2D mapped data size changed"));
        }
        e.gfx()?.pages.unmap(vm, id)?;
    }
    Ok(())
}
/// The CPU copy of a readable texture in guest memory until the next Apply.
fn map(e: &Engine, vm: &mut Runtime, id: i32) -> R<usize> {
    require_readable(e, id)?;
    let view = e.gfx()?.pages.mapped.get(&id).copied();
    if let Some((address, _)) = view {
        return Ok(address);
    }
    let volume = e.gfx()?.volumes.get(&id).map(|v| v.raw()).transpose()?;
    let bytes = match volume {
        Some(bytes) => bytes,
        None => textures::raw_data(e, id)?,
    };
    let address = vm.allocate_domain_storage(bytes.len().max(1), 16)?;
    if let Err(err) = vm.write_native(address, &bytes) {
        vm.release_domain_storage(address)?;
        return Err(err);
    }
    e.gfx()?.pages.mapped.insert(id, (address, bytes.len()));
    Ok(address)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        T2,
        &["UpdateExternalTexture"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            external(e, vm, id, a[1].as_native_int()?)?;
            Ok(None)
        },
    );
    on(vm, e, T2, &["GetWritableImageData"], 1, false, |e, vm, a| {
        if a[1].as_i32()? != 0 {
            return Err(host("Texture2D frame index"));
        }
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::NativeInt(map(e, vm, id)? as isize)))
    });
    // Volumes, arrays and cubemaps map their whole CPU copy.
    for (owner, name, arity) in [
        ("UnityEngine.Texture3D", "GetImageDataPointer", 0usize), ("UnityEngine.Texture3D", "GetImageData", 0),
        ("UnityEngine.Texture2DArray", "GetImageDataPointer", 0), ("UnityEngine.Texture2DArray", "GetImageData", 0),
        ("UnityEngine.CubemapArray", "GetImageDataPointer", 0), ("UnityEngine.CubemapArray", "GetImageData", 0),
        ("UnityEngine.Cubemap", "GetWritableImageData", 1),
    ] {
        on(vm, e, owner, &[name], arity, false, |e, vm, a| {
            let id = resolve(e, e.world()?.id(&a[0])?)?;
            if !e.gfx()?.volumes.contains_key(&id) {
                return Err(host("pixel data of a texture without a CPU pixel copy"));
            }
            Ok(Some(Value::NativeInt(map(e, vm, id)? as isize)))
        });
    }
    // 6000.4: (element, mip level, depth slice) of any texture.
    on(vm, e, "UnityEngine.Texture", &["GetWritableImageDataImpl"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let offset = match e.gfx()?.volumes.get(&id) {
            Some(v) => Some(v.raw_offset(a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?)?),
            None => None,
        };
        if let Some(offset) = offset {
            return Ok(Some(Value::NativeInt((map(e, vm, id)? + offset) as isize)));
        }
        if a[1].as_i32()? != 0 || a[3].as_i32()? != 0 || e.world()?.obj(id)?.class != 28 {
            return Err(host("writable image data of a texture that is not a Texture2D"));
        }
        let mut address = map(e, vm, id)?;
        let format = props::get_num(e, id, "m_TextureFormat", 4.)? as i32;
        for mip in 0..a[2].as_i32()? {
            let (w, h) = mips::size(e, id, mip)?;
            address += crate::unity6::encoded_size(format, w as u32, h as u32).map_err(anyhow_err)?;
        }
        Ok(Some(Value::NativeInt(address as isize)))
    });
    fn create(e: &Engine, vm: &mut Runtime, mono: &Value, size: [i32; 2], format: i32, mips: i32, linear: bool) -> R<()> {
        let p = Pages::new(size[0], size[1], mips, format)?;
        let mut f = Fields::default();
        for (key, n) in [
            ("m_Width", p.width as i64),
            ("m_Height", p.height as i64),
            ("m_MipCount", p.levels as i64),
            ("m_TextureFormat", p.format as i64),
            ("m_ColorSpace", i64::from(!linear)),
        ] {
            props::set_field(&mut f, key, managed::Value::Int(n));
        }
        let id = new_asset(e, vm, mono.as_object()?, 171, "", f)?;
        e.gfx()?.pages.sparse.insert(id, p);
        Ok(())
    }
    on(vm, e, SPARSE, &["Internal_Create"], 6, true, |e, vm, a| {
        create(e, vm, &a[0], [a[1].as_i32()?, a[2].as_i32()?], a[3].as_i32()?, a[5].as_i32()?, bool_arg(&a[4])?)?;
        Ok(None)
    });
    // 2019.4 96FC20 takes a GraphicsFormat; its transfer function selects
    // the color space of the same storage format.
    on(vm, e, SPARSE, &["Internal_Create"], 5, true, |e, vm, a| {
        let graphics = a[3].as_i32()?;
        let format = super::super::graphics_format::texture_id(graphics)?;
        let srgb = super::super::format_utility::traits(graphics).is_some_and(|t| t.srgb);
        create(e, vm, &a[0], [a[1].as_i32()?, a[2].as_i32()?], format, a[4].as_i32()?, !srgb)?;
        Ok(None)
    });
    for ty in ["UnityEngine.Cubemap", "UnityEngine.Texture3D"] {
        on(vm, e, ty, &["UpdateExternalTexture"], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            external(e, vm, id, a[1].as_native_int()?)?;
            Ok(None)
        });
    }
    on(vm, e, SPARSE, &["get_isCreated"], 0, false, |e, _, a| {
        let id = e.world()?.try_id(&a[0]);
        Ok(boolean(id.is_some_and(|id| {
            e.gfx().is_ok_and(|g| g.pages.sparse.contains_key(&id))
        })))
    });
    on(
        vm,
        e,
        SPARSE,
        &["get_tileWidth", "get_tileHeight"],
        0,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            if !e.gfx()?.pages.sparse.contains_key(&id) {
                return Err(host("uncreated SparseTexture"));
            }
            Ok(Some(Value::I32(TILE as i32)))
        },
    );
    for (method, kind) in [("UpdateTile", 0), ("UpdateTileRaw", 1), ("UnloadTile", 2)] {
        on(
            vm,
            e,
            SPARSE,
            &[method],
            if kind == 2 { 3 } else { 4 },
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = (
                    a[1].as_i32()? as usize,
                    a[2].as_i32()? as usize,
                    a[3].as_i32()? as usize,
                );
                let fmt = {
                    let g = e.gfx()?;
                    let p = g
                        .pages
                        .sparse
                        .get(&id)
                        .ok_or_else(|| host("uncreated SparseTexture"))?;
                    p.check(key)?;
                    p.format
                };
                let rgba = match kind {
                    0 => {
                        let data = colors_in(e, vm, &a[4])?;
                        if data.len() != TILE * TILE {
                            return Err(host("invalid SparseTexture Color32 page"));
                        }
                        let raw = textures::encode_texels(data.as_flattened(), fmt)?;
                        Some(volume::decode_texels(&raw, fmt, TILE * TILE)?.into_flattened())
                    }
                    1 => {
                        let data = vm.byte_array(a[4].as_object()?)?;
                        let dim = TILE as u32;
                        if data.len()
                            != crate::unity6::encoded_size(fmt, dim, dim).map_err(anyhow_err)?
                        {
                            return Err(host("invalid SparseTexture raw page size"));
                        }
                        let img = crate::unity6::decode_texture_level(dim, dim, fmt, data)
                            .map_err(anyhow_err)?;
                        Some(textures::flip_rows(&img.rgba, dim, dim))
                    }
                    _ => None,
                };
                let mut g = e.gfx()?;
                g.pages.sparse.get_mut(&id).unwrap().write(key, rgba)?;
                g.texture_updated(id);
                if key.2 == 0 {
                    g.textures.remove(&id);
                }
                Ok(None)
            },
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_pages_are_clipped_flipped_and_unloaded() -> anyhow::Result<()> {
        let mut p = Pages::new(129, 130, -1, 4)?;
        let mut tile = vec![0; TILE * TILE * 4];
        tile[..4].copy_from_slice(&[1, 2, 3, 4]);
        tile[4 * TILE] = 9;
        p.write((1, 1, 0), Some(tile.clone()))?;
        let img = p.flatten(0, 1)?;
        assert_eq!(img.rgba[128 * 4], 9);
        assert_eq!(&img.rgba[257 * 4..258 * 4], &[1, 2, 3, 4]);
        assert!(p.write((1, 1, 1), Some(tile.clone())).is_err());
        p.write((0, 0, 1), Some(tile))?;
        p.write((1, 1, 0), None)?;
        assert!(p.flatten(0, 2)?.rgba.iter().all(|b| *b == 0));
        assert_eq!(p.flatten(1, 3)?.rgba[64 * 64 * 4], 1);
        Ok(())
    }
}

#[test]
#[ignore = "Unity 2018 CoreModule only"]
fn writable_data_and_external_texture() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = std::path::PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2018.2.21f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, T2)?;
    let mut make = || -> R<_> {
        let item = Value::Object(vm.new_object(&ty)?);
        let id = create_texture(&e, &mut vm, &item, 1, 1, 4)?;
        Ok((item, id))
    };
    let (obj, id) = make()?;
    let (dest, other) = make()?;
    let get = vm.find_method(core, T2, "GetWritableImageData", 1)?;
    let ptr = vm
        .invoke(get, &[obj.clone(), Value::I32(0)])?
        .unwrap()
        .as_native_int()? as usize;
    vm.write_native(ptr, &[51, 102, 153, 255])?;
    assert_eq!(pixels(&e, id)?.unwrap().rgba[0], 0);
    let apply = vm.find_method(core, T2, "ApplyImpl", 2)?;
    vm.invoke(apply, &[obj.clone(), Value::I32(0), Value::I32(0)])?;
    assert_eq!(&*pixels(&e, id)?.unwrap().rgba, &[51, 102, 153, 255]);
    let token = handle(&e, &obj)?;
    let update = vm.find_method(core, T2, "UpdateExternalTexture", 1)?;
    vm.invoke(update, &[dest, token])?;
    assert_eq!(&*pixels(&e, other)?.unwrap().rgba, &[51, 102, 153, 255]);
    assert!(external(&e, &mut vm, other, 9999).is_err());
    e.gfx()?.pages.remove(&mut vm, id)?;
    assert_eq!(resolve(&e, other)?, other);
    assert!(vm.read_native(ptr, 1).is_err());
    Ok(())
}
