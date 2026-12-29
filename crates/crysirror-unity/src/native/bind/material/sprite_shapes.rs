// SPDX-License-Identifier: MPL-2.0
//! Sprite owns a list of local-space paths independent of its render mesh.
//! The managed wrapper validates *all* input arrays before changing the
//! path count, then calls the static setter once for each path.
use super::*;
mod span;
use managed::Value as Field;

const SP: &str = "UnityEngine.Sprite";
const SHAPES: &str = "m_PhysicsShape";

fn paths(fields: &Fields) -> R<&[Field]> {
    match fields.get(SHAPES) {
        None => Ok(&[]),
        Some(Field::Array(v)) => Ok(v),
        _ => Err(host("invalid sprite physics shape array")),
    }
}

fn path(fields: &Fields, index: usize) -> R<&[Field]> {
    match paths(fields)?.get(index) {
        Some(Field::Array(v)) => Ok(v),
        _ => Err(host("invalid sprite physics shape index or path")),
    }
}

/// Set by `Sprite.Create` until something asks for the generated shape.
const PENDING: &str = "crysirror:fallback_physics_shape";
/// Alpha and deviation (texels) of the generated outline.
const OPAQUE: u8 = 128;
const DEVIATION: f32 = 1.5;

pub(super) fn request_fallback(fields: &mut Fields) {
    fields.0.push((PENDING.into(), Field::Bool(true)));
}

/// Trace the outline a runtime sprite asked for when it was created.
fn ensure(e: &Engine, id: i32) -> R<()> {
    if !props::with_fields(e, id, |f, _| f.get(PENDING).is_some() && f.get(SHAPES).is_none())? {
        return Ok(());
    }
    let (rect, pivot, ppu, texture) = props::with_fields(e, id, |f, _| {
        let rect = props::floats(f.get("m_Rect"), 4).unwrap_or_else(|| vec![0.0; 4]);
        let pivot = props::floats(f.get("m_Pivot"), 2).unwrap_or_else(|| vec![0.5; 2]);
        let texture = f.fields("m_RD").and_then(|rd| rd.pptr("texture")).map(|p| p.path_id as i32);
        (rect, pivot, f.float("m_PixelsToUnits").unwrap_or(100.0) as f32, texture)
    })?;
    let (w, h) = (rect[2].round().max(0.0) as usize, rect[3].round().max(0.0) as usize);
    let mut paths = Vec::new();
    if let Some(p) = texture.filter(|&t| t != 0).map(|t| pixels(e, t)).transpose()?.flatten() {
        // Texels are stored top row first; sprite space counts from the bottom.
        let (left, bottom) = (rect[0].round().max(0.0) as usize, rect[1].round().max(0.0) as usize);
        let (tw, th) = (p.width as usize, p.height as usize);
        let mut alpha = vec![0u8; w * h];
        for y in 0..h.min(th.saturating_sub(bottom)) {
            let row = (th - 1 - bottom - y) * tw;
            for x in 0..w.min(tw.saturating_sub(left)) {
                alpha[y * w + x] = p.rgba[(row + left + x) * 4 + 3];
            }
        }
        paths = crysirror_scene::outline::mask_outlines(&alpha, w, h, OPAQUE, DEVIATION);
    }
    if paths.is_empty() {
        let (w, h) = (rect[2], rect[3]);
        paths.push(vec![Vec2::ZERO, Vec2::new(w, 0.0), Vec2::new(w, h), Vec2::new(0.0, h)]);
    }
    let origin = Vec2::new(pivot[0] * rect[2], pivot[1] * rect[3]);
    let paths = paths
        .into_iter()
        .map(|path| Field::Array(path.into_iter().map(|p| Field::Floats(((p - origin) / ppu).to_array().to_vec())).collect()))
        .collect();
    props::update_fields(e, id, |f| f.0.push((SHAPES.into(), Field::Array(paths))))?;
    Ok(())
}

/// Every path of the sprite's physics shape, in units around the pivot.
pub(crate) fn physics_paths(e: &Engine, id: i32) -> R<Vec<Vec<Vec2>>> {
    ensure(e, id)?;
    props::with_fields(e, id, |f, _| {
        paths(f)?
            .iter()
            .map(|p| match p {
                Field::Array(points) => points
                    .iter()
                    .map(|v| props::floats(Some(v), 2).map(|p| Vec2::new(p[0], p[1])).ok_or_else(|| host("invalid sprite physics vertex")))
                    .collect(),
                _ => Err(host("invalid sprite physics path")),
            })
            .collect()
    })?
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    span::install(vm,e);
    on(vm, e, SP, &["GetPhysicsShapeCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        ensure(e, id)?;
        let count = props::with_fields(e, id, |f, _| paths(f).map(<[_]>::len))??;
        Ok(Some(Value::I32(count as i32)))
    });
    on(
        vm,
        e,
        SP,
        &["Internal_GetPhysicsShapePointCount"],
        1,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            ensure(e, id)?;
            let i = a[1].as_i32()? as usize;
            let n = props::with_fields(e, id, |f, _| path(f, i).map(<[_]>::len))??;
            Ok(Some(Value::I32(n as i32)))
        },
    );
    on(vm, e, SP, &["GetPhysicsShapeImpl"], 3, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        ensure(e, id)?;
        let i = a[1].as_i32()? as usize;
        let points = props::with_fields(e, id, |f, _| {
            path(f, i)?
                .iter()
                .map(|value| {
                    let p = props::floats(Some(value), 2)
                        .filter(|p| p.len() == 2)
                        .ok_or_else(|| host("invalid sprite physics vertex"))?;
                    Ok(Vec2::new(p[0], p[1]))
                })
                .collect::<R<Vec<_>>>()
        })??;
        let values = points
            .into_iter()
            .map(|p| e.layouts.new_vec2(vm, p))
            .collect::<R<_>>()?;
        vm.list_assign(a[2].as_object()?, values)?;
        Ok(None)
    });
    on(
        vm,
        e,
        SP,
        &["OverridePhysicsShapeCount"],
        2,
        true,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let count =
                usize::try_from(a[1].as_i32()?).map_err(|_| host("negative sprite path count"))?;
            if vm
                .resource_limits()
                .max_native_allocation_bytes
                .is_some_and(|limit| count > limit / std::mem::size_of::<Field>())
            {
                return Err(host("sprite paths exceed the native allocation limit"));
            }
            let mut next = Vec::new();
            next.try_reserve_exact(count)
                .map_err(|_| host("sprite path allocation failed"))?;
            next.resize_with(count, || Field::Array(Vec::new()));
            e.gfx()?.sprites.clear_outlines(vm,id,None)?;
            props::update_fields(e, id, |fields| {
                fields.0.retain(|(name, _)| name != SHAPES);
                fields.0.push((SHAPES.into(), Field::Array(next)));
            })?;
            Ok(None)
        },
    );
    on(vm, e, SP, &["OverridePhysicsShape"], 3, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let index = a[2].as_i32()? as usize;
        let vertices = vm.array_values(&a[1])?;
        if vertices.len() < 3 {
            return Err(host("sprite path needs three vertices"));
        }
        let points = vertices
            .iter()
            .map(|v| Ok(Field::Floats(e.layouts.vec2(vm, v)?.to_array().to_vec())))
            .collect::<R<Vec<_>>>()?;
        let mut replaced = false;
        props::update_fields(e, id, |fields| {
            if let Some((_, Field::Array(paths))) =
                fields.0.iter_mut().find(|(name, _)| name == SHAPES)
                && let Some(slot) = paths.get_mut(index)
            {
                *slot = Field::Array(points);
                replaced = true;
            }
        })?;
        if !replaced {
            return Err(host("invalid sprite physics shape index"));
        }
        e.gfx()?.sprites.clear_outlines(vm,id,Some(index))?;
        Ok(None)
    });
}
