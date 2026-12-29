// SPDX-License-Identifier: MPL-2.0
//! TextureFormat and GraphicsFormat are different enums in the player ABI.
//! Rows use the 2018.2/2019.4 UnityEngine.CoreModule values. Quantities are
//! bytes per storage block, not bytes per decoded RGBA pixel.
use super::on;
use crate::native::{
    Shared, host,
    math::{bool_arg, boolean},
};
use crysirror_dotnet::clr::{Runtime, Value};

struct Format {
    texture: i32,
    linear: i32,
    srgb: i32,
    bytes: i32,
    width: i32,
    height: i32,
}
const fn row(t: i32, l: i32, s: i32, b: i32, w: i32, h: i32) -> Format {
    Format {
        texture: t,
        linear: l,
        srgb: s,
        bytes: b,
        width: w,
        height: h,
    }
}
const FORMATS: &[Format] = &[
    row(63, 5, 1, 1, 1, 1),
    row(62, 6, 2, 2, 1, 1),
    row(3, 7, 3, 3, 1, 1),
    row(4, 8, 4, 4, 1, 1),
    row(14, 59, 57, 4, 1, 1),
    row(9, 21, 21, 2, 1, 1),
    row(7, 68, 68, 2, 1, 1),
    row(13, 66, 66, 2, 1, 1),
    row(15, 45, 45, 2, 1, 1),
    row(16, 46, 46, 4, 1, 1),
    row(17, 48, 48, 8, 1, 1),
    row(18, 49, 49, 4, 1, 1),
    row(19, 50, 50, 8, 1, 1),
    row(20, 52, 52, 16, 1, 1),
    row(22, 73, 73, 4, 1, 1),
    row(10, 97, 96, 8, 4, 4),
    row(12, 101, 100, 16, 4, 4),
    row(24, 106, 106, 16, 4, 4),
    row(25, 109, 108, 16, 4, 4),
    row(26, 102, 102, 8, 4, 4),
    row(27, 104, 104, 16, 4, 4),
    row(30, 111, 110, 8, 8, 4),
    row(31, 115, 114, 8, 8, 4),
    row(32, 113, 112, 8, 4, 4),
    row(33, 117, 116, 8, 4, 4),
    row(34, 118, 118, 8, 4, 4),
    row(41, 125, 125, 8, 4, 4),
    row(42, 126, 126, 8, 4, 4),
    row(43, 127, 127, 16, 4, 4),
    row(44, 128, 128, 16, 4, 4),
    row(45, 120, 119, 8, 4, 4),
    row(46, 122, 121, 8, 4, 4),
    row(47, 124, 123, 16, 4, 4),
    row(48, 130, 129, 16, 4, 4),
    row(49, 132, 131, 16, 5, 5),
    row(50, 134, 133, 16, 6, 6),
    row(51, 136, 135, 16, 8, 8),
    row(52, 138, 137, 16, 10, 10),
    row(53, 140, 139, 16, 12, 12),
];
fn from_texture(id: i32) -> Option<&'static Format> {
    let storage = match id {
        28 => 10,
        29 => 12,
        54..=59 => id - 6,
        64 => 34,
        65 => 47,
        _ => id,
    };
    FORMATS.iter().find(|f| f.texture == storage)
}
fn from_graphics(id: i32) -> Option<&'static Format> {
    FORMATS.iter().find(|f| f.linear == id || f.srgb == id)
}
pub(super) fn texture_id(id: i32) -> crate::native::R<i32> {
    from_graphics(id)
        .map(|f| f.texture)
        .ok_or_else(|| host(format!("unmapped Unity graphics format {id}")))
}
pub(super) fn graphics(t: i32, srgb: bool) -> crate::native::R<i32> {
    // Alpha-only and legacy ARGB buffer layouts are swizzled on the desktop
    // backend to single-channel and RGBA storage respectively.
    let storage = match t {
        1 => return Ok(5),
        5 => 4,
        _ => t,
    };
    let f =
        from_texture(storage).ok_or_else(|| host(format!("unmapped Unity texture format {t}")))?;
    Ok(if srgb { f.srgb } else { f.linear })
}
const DEPTH_AUTO: i32 = 142;
const SHADOW_AUTO: i32 = 143;

// Desktop World textures use RGBA8 for LDR render targets and RGBA16F for HDR.
fn render_graphics(id: i32, srgb: bool) -> crate::native::R<i32> {
    Ok(match id {
        0 | 7 => {
            if srgb {
                4
            } else {
                8
            }
        }
        2 | 9 => 48,
        4 => 68,
        5 => 67,
        6 => 72,
        8 => 75,
        10 => 24,
        11 => 52,
        12 => 50,
        13 => 46,
        14 => 49,
        15 => 45,
        16 => 5,
        17 => 44,
        18 => 42,
        19 => 41,
        20 => {
            if srgb {
                57
            } else {
                59
            }
        }
        22 => 74,
        23 => 22,
        24 => 32,
        25 => 6,
        26 => {
            if srgb {
                81
            } else {
                82
            }
        }
        27 => {
            if srgb {
                83
            } else {
                84
            }
        }
        28 => 21,
        _ => return Err(host(format!("unmapped Unity render texture format {id}"))),
    })
}
fn render_id(id: i32) -> crate::native::R<i32> {
    Ok(match id {
        4 | 8 => 0,
        48 => 2,
        68 => 4,
        67 => 5,
        72 => 6,
        75 => 8,
        24 => 10,
        52 => 11,
        50 => 12,
        46 => 13,
        49 => 14,
        45 => 15,
        5 => 16,
        44 => 17,
        42 => 18,
        41 => 19,
        57 | 59 => 20,
        74 => 22,
        22 => 23,
        32 => 24,
        6 => 25,
        81 | 82 => 26,
        83 | 84 => 27,
        21 => 28,
        90..=94 | DEPTH_AUTO => 1,
        SHADOW_AUTO => 3,
        _ => {
            return Err(host(format!(
                "graphics format {id} has no mapped RenderTextureFormat"
            )));
        }
    })
}
fn transfer_pair(id: i32) -> (i32, i32) {
    if let Some(f) = from_graphics(id) {
        return (f.linear, f.srgb);
    }
    match id {
        56 | 58 => (58, 56),
        81 | 82 => (82, 81),
        83 | 84 => (84, 83),
        85 | 86 => (86, 85),
        98 | 99 => (99, 98),
        _ => (id, id),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const U: &str = "UnityEngine.Experimental.Rendering.GraphicsFormatUtility";
    on(
        vm,
        e,
        U,
        &["GetGraphicsFormat_Native_RenderTextureFormat"],
        2,
        true,
        |e, _, a| {
            let id = a[0].as_i32()?;
            // Depth and Shadowmap: no colour format since 2022.1, the
            // automatic ones before.
            Ok(Some(Value::I32(match id {
                1 | 3 if e.since(2022, 1) => 0,
                1 => DEPTH_AUTO,
                3 => SHADOW_AUTO,
                _ => render_graphics(id, bool_arg(&a[1])?)?,
            })))
        },
    );
    on(vm, e, U, &["GetRenderTextureFormat"], 1, true, |_, _, a| {
        Ok(Some(Value::I32(render_id(a[0].as_i32()?)?)))
    });
    on(
        vm,
        e,
        U,
        &["GetGraphicsFormat_Native_TextureFormat"],
        2,
        true,
        |_, _, a| {
            Ok(Some(Value::I32(graphics(
                a[0].as_i32()?,
                bool_arg(&a[1])?,
            )?)))
        },
    );
    on(
        vm,
        e,
        U,
        &["GetTextureFormat_Native_GraphicsFormat"],
        1,
        true,
        |_, _, a| Ok(Some(Value::I32(texture_id(a[0].as_i32()?)?))),
    );
    on(
        vm,
        e,
        U,
        &["IsCompressedTextureFormat"],
        1,
        true,
        |_, _, a| {
            let t = a[0].as_i32()?;
            Ok(boolean(matches!(t,10|12|24..=34|41..=61|64..=71)))
        },
    );
    for name in [
        "GetSRGBFormat",
        "GetLinearFormat",
        "IsSRGBFormat",
        "IsCompressedFormat",
        "GetBlockWidth",
        "GetBlockHeight",
        "GetBlockSize",
    ] {
        on(vm, e, U, &[name], 1, true, move |_, _, a| {
            let id = a[0].as_i32()?;
            if id == 0 {
                return Ok(Some(Value::I32(0)));
            }
            let f = from_graphics(id);
            let result = match name {
                "GetSRGBFormat" => transfer_pair(id).1,
                "GetLinearFormat" => transfer_pair(id).0,
                "IsSRGBFormat" => i32::from(transfer_pair(id).0 != id),
                "IsCompressedFormat" => i32::from((96..=140).contains(&id)),
                _ => {
                    let f =
                        f.ok_or_else(|| host(format!("unmapped graphics block layout {id}")))?;
                    match name {
                        "GetBlockWidth" => f.width,
                        "GetBlockHeight" => f.height,
                        _ => f.bytes,
                    }
                }
            };
            Ok(Some(Value::I32(result)))
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rgba_and_bc_storage_preserve_color_space_and_block_layout() {
        assert_eq!(graphics(4, true).unwrap(), 4);
        assert_eq!(graphics(4, false).unwrap(), 8);
        assert_eq!(texture_id(8).unwrap(), 4);
        assert_eq!(graphics(10, false).unwrap(), 97);
        let b = from_graphics(96).unwrap();
        assert_eq!((b.bytes, b.width, b.height), (8, 4, 4));
        assert_eq!(graphics(17, true).unwrap(), 48);
        assert_eq!(graphics(50, true).unwrap(), 133);
        assert!(texture_id(-1).is_err());
    }
}
