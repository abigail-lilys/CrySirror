// SPDX-License-Identifier: MPL-2.0
//! Graphics.CopyTexture transfers texels without sampling or binding a render target.
use super::*;
use crate::native::{
    bind::{
        material::{self, mips},
        rendertexture,
    },
    host,
};

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, arity) in [
        ("CopyTexture_Full", 2),
        ("CopyTexture_Slice_AllMips", 4),
        ("CopyTexture_Slice", 6),
        ("CopyTexture_Region", 12),
    ] {
        on(
            vm,
            e,
            "UnityEngine.Graphics",
            &[name],
            arity,
            true,
            |e, _, a| {
                copy(e, a)?;
                Ok(None)
            },
        );
    }
}

pub(in crate::native::bind) fn copy(e: &Engine, a: &[Value]) -> R<()> {
    let n = |i: usize| a[i].as_i32();
    let to = match a.len() {
        2 => 1,
        4 => 2,
        6 => 3,
        _ => 7,
    };
    let src = e.world()?.id(&a[0])?;
    let dst = e.world()?.id(&a[to])?;
    if to > 1 && (n(1)? != 0 || n(to + 1)? != 0) {
        return Err(host("CopyTexture: array or cube slice unsupported"));
    }
    for id in [src, dst] {
        let class = e.world()?.obj(id)?.class;
        if rendertexture::is_render_texture(class) {
            rendertexture::ensure_pixels(e, id)?;
        } else if class != material::CLASS_TEXTURE_2D {
            return Err(host("CopyTexture: requires a 2D texture"));
        }
    }
    let (sm, dm, count) = if to < 3 {
        let count = mips::count(e, src)?;
        if count != mips::count(e, dst)? {
            return Err(host("CopyTexture: mip count mismatch"));
        }
        (0, 0, count)
    } else {
        (n(2)?, n(to + 2)?, 1)
    };
    // Resolve the whole request before modifying a destination, including
    // overlapping self-copies and lazy source levels.
    let mut copies = Vec::new();
    for level in 0..count {
        let mut p = mips::published(e, src, sm + level)?;
        let dest = dm + level;
        let size = mips::size(e, dst, dest)?;
        if to == 7 {
            let mut target = mips::published(e, dst, dest)?;
            let rect = [n(3)?, n(4)?, n(5)?, n(6)?, n(10)?, n(11)?];
            region(&p, &mut target, rect)?;
            p = target;
        } else if (p.width as i32, p.height as i32) != size {
            return Err(host("CopyTexture: level dimensions differ"));
        }
        copies.push((dest as u32, p));
    }
    mips::copy_levels(e, dst, copies)
}

fn region(src: &Pixels, dst: &mut Pixels, [sx, sy, w, h, dx, dy]: [i32; 6]) -> R<()> {
    if w <= 0
        || h <= 0
        || sx < 0
        || sy < 0
        || dx < 0
        || dy < 0
        || sx > src.width as i32 - w
        || sy > src.height as i32 - h
        || dx > dst.width as i32 - w
        || dy > dst.height as i32 - h
    {
        return Err(host("CopyTexture: region outside mip level"));
    }
    let data = std::sync::Arc::make_mut(&mut dst.rgba);
    for row in 0..h {
        let a = ((src.height as usize - 1 - (sy + row) as usize) * src.width as usize
            + sx as usize)
            * 4;
        let b = ((dst.height as usize - 1 - (dy + row) as usize) * dst.width as usize
            + dx as usize)
            * 4;
        let len = w as usize * 4;
        data[b..b + len].copy_from_slice(&src.rgba[a..a + len]);
    }
    Ok(())
}
