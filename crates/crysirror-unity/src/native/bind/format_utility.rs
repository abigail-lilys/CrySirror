// SPDX-License-Identifier: MPL-2.0
//! `GraphicsFormatUtility`: format traits derived from the GraphicsFormat
//! enum as declared in the players' UnityEngine assemblies (2019.4 to
//! 2022.3; unknown formats are rejected) and mip sizes. TextureFormat
//! conversion uses the table in `graphics_format`.
//!
//! Format strings are the enum names. Swizzles are the identity for present
//! channels, 0 for absent colour and 1 for absent alpha; BGR-ordered formats
//! report themselves as swizzle formats.
use super::{on, props};
use crate::native::{Engine, R, Shared, host, math::boolean};
use crysirror_dotnet::clr::{Runtime, Value};

#[rustfmt::skip]
const NAMES: &[(i32, &str)] = &[
    (0, "None"), (1, "R8_SRGB"), (2, "R8G8_SRGB"), (3, "R8G8B8_SRGB"), (4, "R8G8B8A8_SRGB"), (5, "R8_UNorm"), (6, "R8G8_UNorm"),
    (7, "R8G8B8_UNorm"), (8, "R8G8B8A8_UNorm"), (9, "R8_SNorm"), (10, "R8G8_SNorm"), (11, "R8G8B8_SNorm"), (12, "R8G8B8A8_SNorm"),
    (13, "R8_UInt"), (14, "R8G8_UInt"), (15, "R8G8B8_UInt"), (16, "R8G8B8A8_UInt"), (17, "R8_SInt"), (18, "R8G8_SInt"),
    (19, "R8G8B8_SInt"), (20, "R8G8B8A8_SInt"), (21, "R16_UNorm"), (22, "R16G16_UNorm"), (23, "R16G16B16_UNorm"),
    (24, "R16G16B16A16_UNorm"), (25, "R16_SNorm"), (26, "R16G16_SNorm"), (27, "R16G16B16_SNorm"), (28, "R16G16B16A16_SNorm"),
    (29, "R16_UInt"), (30, "R16G16_UInt"), (31, "R16G16B16_UInt"), (32, "R16G16B16A16_UInt"), (33, "R16_SInt"), (34, "R16G16_SInt"),
    (35, "R16G16B16_SInt"), (36, "R16G16B16A16_SInt"), (37, "R32_UInt"), (38, "R32G32_UInt"), (39, "R32G32B32_UInt"),
    (40, "R32G32B32A32_UInt"), (41, "R32_SInt"), (42, "R32G32_SInt"), (43, "R32G32B32_SInt"), (44, "R32G32B32A32_SInt"),
    (45, "R16_SFloat"), (46, "R16G16_SFloat"), (47, "R16G16B16_SFloat"), (48, "R16G16B16A16_SFloat"), (49, "R32_SFloat"),
    (50, "R32G32_SFloat"), (51, "R32G32B32_SFloat"), (52, "R32G32B32A32_SFloat"), (56, "B8G8R8_SRGB"), (57, "B8G8R8A8_SRGB"),
    (58, "B8G8R8_UNorm"), (59, "B8G8R8A8_UNorm"), (60, "B8G8R8_SNorm"), (61, "B8G8R8A8_SNorm"), (62, "B8G8R8_UInt"),
    (63, "B8G8R8A8_UInt"), (64, "B8G8R8_SInt"), (65, "B8G8R8A8_SInt"), (66, "R4G4B4A4_UNormPack16"), (67, "B4G4R4A4_UNormPack16"),
    (68, "R5G6B5_UNormPack16"), (69, "B5G6R5_UNormPack16"), (70, "R5G5B5A1_UNormPack16"), (71, "B5G5R5A1_UNormPack16"),
    (72, "A1R5G5B5_UNormPack16"), (73, "E5B9G9R9_UFloatPack32"), (74, "B10G11R11_UFloatPack32"), (75, "A2B10G10R10_UNormPack32"),
    (76, "A2B10G10R10_UIntPack32"), (77, "A2B10G10R10_SIntPack32"), (78, "A2R10G10B10_UNormPack32"), (79, "A2R10G10B10_UIntPack32"),
    (80, "A2R10G10B10_SIntPack32"), (81, "A2R10G10B10_XRSRGBPack32"), (82, "A2R10G10B10_XRUNormPack32"),
    (83, "R10G10B10_XRSRGBPack32"), (84, "R10G10B10_XRUNormPack32"), (85, "A10R10G10B10_XRSRGBPack32"),
    (86, "A10R10G10B10_XRUNormPack32"), (90, "D16_UNorm"), (91, "D24_UNorm"), (92, "D24_UNorm_S8_UInt"), (93, "D32_SFloat"),
    (94, "D32_SFloat_S8_UInt"), (95, "S8_UInt"), (96, "RGBA_DXT1_SRGB"), (97, "RGBA_DXT1_UNorm"), (98, "RGBA_DXT3_SRGB"),
    (99, "RGBA_DXT3_UNorm"), (100, "RGBA_DXT5_SRGB"), (101, "RGBA_DXT5_UNorm"), (102, "R_BC4_UNorm"), (103, "R_BC4_SNorm"),
    (104, "RG_BC5_UNorm"), (105, "RG_BC5_SNorm"), (106, "RGB_BC6H_UFloat"), (107, "RGB_BC6H_SFloat"), (108, "RGBA_BC7_SRGB"),
    (109, "RGBA_BC7_UNorm"), (110, "RGB_PVRTC_2Bpp_SRGB"), (111, "RGB_PVRTC_2Bpp_UNorm"), (112, "RGB_PVRTC_4Bpp_SRGB"),
    (113, "RGB_PVRTC_4Bpp_UNorm"), (114, "RGBA_PVRTC_2Bpp_SRGB"), (115, "RGBA_PVRTC_2Bpp_UNorm"), (116, "RGBA_PVRTC_4Bpp_SRGB"),
    (117, "RGBA_PVRTC_4Bpp_UNorm"), (118, "RGB_ETC_UNorm"), (119, "RGB_ETC2_SRGB"), (120, "RGB_ETC2_UNorm"),
    (121, "RGB_A1_ETC2_SRGB"), (122, "RGB_A1_ETC2_UNorm"), (123, "RGBA_ETC2_SRGB"), (124, "RGBA_ETC2_UNorm"), (125, "R_EAC_UNorm"),
    (126, "R_EAC_SNorm"), (127, "RG_EAC_UNorm"), (128, "RG_EAC_SNorm"), (129, "RGBA_ASTC4X4_SRGB"), (130, "RGBA_ASTC4X4_UNorm"),
    (131, "RGBA_ASTC5X5_SRGB"), (132, "RGBA_ASTC5X5_UNorm"), (133, "RGBA_ASTC6X6_SRGB"), (134, "RGBA_ASTC6X6_UNorm"),
    (135, "RGBA_ASTC8X8_SRGB"), (136, "RGBA_ASTC8X8_UNorm"), (137, "RGBA_ASTC10X10_SRGB"), (138, "RGBA_ASTC10X10_UNorm"),
    (139, "RGBA_ASTC12X12_SRGB"), (140, "RGBA_ASTC12X12_UNorm"), (145, "RGBA_ASTC4X4_UFloat"), (146, "RGBA_ASTC5X5_UFloat"), (147, "RGBA_ASTC6X6_UFloat"),
    (148, "RGBA_ASTC8X8_UFloat"), (149, "RGBA_ASTC10X10_UFloat"), (150, "RGBA_ASTC12X12_UFloat"), (151, "D16_UNorm_S8_UInt"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Traits {
    pub color: u32,
    pub alpha: u32,
    /// Block width, height and bytes (1×1 for uncompressed).
    pub block: (u32, u32, u32),
    pub srgb: bool,
    pub signed: bool,
    pub float: bool,
    pub half: bool,
    pub integer: bool,
    pub norm: bool,
    pub packed: bool,
    pub bgr: bool,
    pub xr: bool,
    pub compressed: Option<&'static str>,
}

pub(crate) fn name(format: i32) -> Option<&'static str> {
    NAMES.iter().find(|(v, _)| *v == format).map(|(_, n)| *n)
}

pub(crate) fn traits(format: i32) -> Option<Traits> {
    let n = name(format)?;
    let mut t = Traits { srgb: n.contains("SRGB"), signed: n.contains("SNorm") || n.contains("SInt") || n.contains("SFloat"), ..Traits::default() };
    t.integer = n.contains("UInt") || n.contains("SInt");
    t.norm = n.contains("Norm") || t.srgb;
    t.float = n.contains("Float");
    t.packed = n.contains("Pack");
    t.xr = n.contains("_XR");
    if format == 0 {
        t.block = (1, 1, 0);
        return Some(t);
    }
    let compressed = [("DXT", "DXT"), ("BC", "BC"), ("PVRTC", "PVRTC"), ("ETC", "ETC"), ("EAC", "EAC"), ("ASTC", "ASTC")]
        .into_iter().find(|(k, _)| n.contains(k)).map(|(_, v)| v);
    if let Some(kind) = compressed {
        t.compressed = Some(kind);
        let head = n.split('_').next().unwrap_or("");
        t.alpha = u32::from(head.contains('A') || n.contains("_A1_"));
        t.color = head.chars().filter(|c| matches!(c, 'R' | 'G' | 'B')).count() as u32;
        let (bw, bh) = if kind == "ASTC" {
            let dims = n.split("ASTC").nth(1).and_then(|s| s.split('_').next()).unwrap_or("4X4");
            let mut it = dims.split('X').map(|d| d.parse::<u32>().unwrap_or(4));
            (it.next().unwrap_or(4), it.next().unwrap_or(4))
        } else if n.contains("2Bpp") { (8, 4) } else { (4, 4) };
        let bytes = match kind {
            "DXT" if n.contains("DXT1") => 8,
            "BC" if n.contains("BC4") => 8,
            "ETC" if !n.starts_with("RGBA_ETC2") => 8,
            "EAC" if n.starts_with("R_") => 8,
            "PVRTC" => 8,
            _ => 16,
        };
        t.block = (bw, bh, bytes);
        t.half = n.contains("BC6H") || n.ends_with("UFloat");
        t.float = t.half;
        return Some(t);
    }
    let (depth, stencil) = depth_stencil_bits(format);
    if (depth, stencil) != (0, 0) {
        t.block = (1, 1, match (depth, stencil) { (32, 8) => 8, (0, _) => 1, (16, 0) => 2, _ => 4 });
        return Some(t);
    }
    // Uncompressed: channel letters with bit widths, e.g. A2B10G10R10.
    let head = n.split('_').next().unwrap_or("");
    let mut bits = 0u32;
    let mut chars = head.chars().peekable();
    let mut first = None;
    while let Some(c) = chars.next() {
        let mut digits = String::new();
        while let Some(d) = chars.peek().filter(|d| d.is_ascii_digit()) {
            digits.push(*d);
            chars.next();
        }
        let w: u32 = digits.parse().unwrap_or(0);
        bits += w;
        match c {
            'R' | 'G' | 'B' => t.color += 1,
            'A' => t.alpha += 1,
            _ => {}
        }
        if first.is_none() && c != 'A' {
            first = Some(c);
        }
        if c == 'R' || c == 'G' || c == 'B' || c == 'A' {
            t.half |= t.float && w == 16;
        }
    }
    // E5B9G9R9 counts E as a shared exponent.
    if head.starts_with('E') {
        t.color = 3;
    }
    t.bgr = first == Some('B');
    t.block = (1, 1, bits.div_ceil(8));
    Some(t)
}

/// Depth and stencil bits; zero for colour formats.
pub(crate) fn depth_stencil_bits(format: i32) -> (i32, i32) {
    match format {
        90 => (16, 0),
        91 => (24, 0),
        92 => (24, 8),
        93 => (32, 0),
        94 => (32, 8),
        95 => (0, 8),
        151 => (16, 8),
        _ => (0, 0),
    }
}

pub(crate) fn need(format: i32) -> R<Traits> {
    traits(format).ok_or_else(|| host(format!("GraphicsFormat {format} is not available in this player")))
}

/// Bytes of one mip level.
pub(crate) fn mip_size(format: i32, width: u32, height: u32, depth: u32) -> R<u64> {
    let t = need(format)?;
    let (bw, bh, bytes) = t.block;
    let (w, h) = if t.compressed == Some("PVRTC") { (width.max(bw * 2), height.max(8)) } else { (width.max(1), height.max(1)) };
    u64::from(bytes)
        .checked_mul(u64::from(w.div_ceil(bw)))
        .and_then(|size| size.checked_mul(u64::from(h.div_ceil(bh))))
        .and_then(|size| size.checked_mul(u64::from(depth.max(1))))
        .ok_or_else(|| host("GraphicsFormat mip size exceeds UInt64"))
}

pub(crate) fn texture_format_of(e: &Engine, id: i32) -> R<i32> {
    let (f, _) = super::material::asset_fields(e, id).or_else(|_| props::component_fields(e, id))?;
    if let Some(g) = f.int("m_GraphicsFormat").or_else(|| f.int("m_ColorFormat")) {
        return Ok(g as i32);
    }
    let Some(texture) = f.int("m_TextureFormat") else { return Err(host("texture has no recorded format")) };
    // m_ColorSpace 1 = sRGB sampling.
    let srgb = f.int("m_ColorSpace").unwrap_or(1) == 1;
    super::graphics_format::graphics(texture as i32, srgb)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const U: &str = "UnityEngine.Experimental.Rendering.GraphicsFormatUtility";
    type Pred = fn(&Traits, i32) -> bool;
    let predicates: &[(&str, Pred)] = &[
        ("IsSRGBFormat", |t, _| t.srgb),
        ("IsSignedFormat", |t, _| t.signed),
        ("IsUnsignedFormat", |t, f| f != 0 && !t.signed),
        ("IsFloatFormat", |t, _| t.float),
        ("IsHalfFormat", |t, _| t.half),
        ("IsIEEE754Format", |t, _| t.float && !t.packed && t.compressed.is_none()),
        ("IsIntegerFormat", |t, _| t.integer),
        ("IsUIntFormat", |t, _| t.integer && !t.signed),
        ("IsSIntFormat", |t, _| t.integer && t.signed),
        ("IsNormFormat", |t, _| t.norm),
        ("IsUNormFormat", |t, _| t.norm && !t.signed),
        ("IsSNormFormat", |t, _| t.norm && t.signed),
        ("IsPackedFormat", |t, _| t.packed),
        ("Is16BitPackedFormat", |t, _| t.packed && t.block.2 == 2),
        ("IsCompressedFormat", |t, _| t.compressed.is_some()),
        ("IsDXTCFormat", |t, _| t.compressed == Some("DXT")),
        ("IsRGTCFormat", |t, f| t.compressed == Some("BC") && (102..=105).contains(&f)),
        ("IsBPTCFormat", |t, f| t.compressed == Some("BC") && (106..=109).contains(&f)),
        ("IsBCFormat", |t, _| matches!(t.compressed, Some("DXT" | "BC"))),
        ("IsPVRTCFormat", |t, _| t.compressed == Some("PVRTC")),
        ("IsETCFormat", |t, _| t.compressed == Some("ETC")),
        ("IsEACFormat", |t, _| t.compressed == Some("EAC")),
        ("IsASTCFormat", |t, _| t.compressed == Some("ASTC")),
        ("HasAlphaChannel", |t, _| t.alpha > 0),
        ("IsAlphaOnlyFormat", |t, f| f != 0 && t.color == 0 && t.alpha > 0),
        ("IsAlphaTestFormat", |t, _| t.alpha > 0 && t.compressed.is_none_or(|_| true)),
        ("IsSwizzleFormat", |t, _| t.bgr),
        ("IsXRFormat", |t, _| t.xr),
        ("IsDepthFormat", |_, f| depth_stencil_bits(f).0 > 0),
        ("IsStencilFormat", |_, f| depth_stencil_bits(f).1 > 0),
    ];
    for &(name, pred) in predicates {
        on(vm, e, U, &[name], 1, true, move |_, _, a| {
            let f = a[0].as_i32()?;
            Ok(boolean(pred(&need(f)?, f)))
        });
    }
    on(vm, e, U, &["GetColorComponentCount"], 1, true, |_, _, a| Ok(Some(Value::I32(need(a[0].as_i32()?)?.color as i32))));
    on(vm, e, U, &["GetAlphaComponentCount"], 1, true, |_, _, a| Ok(Some(Value::I32(need(a[0].as_i32()?)?.alpha as i32))));
    on(vm, e, U, &["GetComponentCount"], 1, true, |_, _, a| { let t = need(a[0].as_i32()?)?; Ok(Some(Value::I32((t.color + t.alpha) as i32))) });
    on(vm, e, U, &["GetBlockSize"], 1, true, |_, _, a| Ok(Some(Value::I32(need(a[0].as_i32()?)?.block.2 as i32))));
    on(vm, e, U, &["GetBlockWidth"], 1, true, |_, _, a| Ok(Some(Value::I32(need(a[0].as_i32()?)?.block.0 as i32))));
    on(vm, e, U, &["GetBlockHeight"], 1, true, |_, _, a| Ok(Some(Value::I32(need(a[0].as_i32()?)?.block.1 as i32))));
    on(vm, e, U, &["GetFormatString"], 1, true, |e, vm, a| {
        let f = a[0].as_i32()?;
        e.string(vm, name(f).ok_or_else(|| host(format!("GraphicsFormat {f} is not available in this player")))?)
    });
    for (i, method) in ["GetSwizzleR", "GetSwizzleG", "GetSwizzleB", "GetSwizzleA"].into_iter().enumerate() {
        on(vm, e, U, &[method], 1, true, move |_, _, a| {
            let t = need(a[0].as_i32()?)?;
            // FormatSwizzle: R 0, G 1, B 2, A 3, Zero 4, One 5.
            let present = if i == 3 { t.alpha > 0 } else { (i as u32) < t.color };
            Ok(Some(Value::I32(if present { i as i32 } else if i == 3 { 5 } else { 4 })))
        });
    }
    on(vm, e, U, &["GetTextureFormat"], 1, true, |_, _, a| {
        let f = a[0].as_i32()?;
        need(f)?;
        Ok(Some(Value::I32(super::graphics_format::texture_id(f)?)))
    });
    on(vm, e, U, &["GetFormat"], 1, true, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(texture_format_of(e, id)?)))
    });
    // Alpha-capable counterpart: RGB formats gain alpha, others are kept.
    on(vm, e, U, &["ConvertToAlphaFormat"], 1, true, |_, _, a| {
        let f = a[0].as_i32()?;
        need(f)?;
        let n = name(f).unwrap_or("");
        let target = match n {
            "R8G8B8_SRGB" | "R8G8B8_UNorm" | "R8G8B8_SNorm" | "R8G8B8_UInt" | "R8G8B8_SInt" | "B8G8R8_SRGB" | "B8G8R8_UNorm"
            | "B8G8R8_SNorm" | "B8G8R8_UInt" | "B8G8R8_SInt" | "R16G16B16_UNorm" | "R16G16B16_SNorm" | "R16G16B16_UInt"
            | "R16G16B16_SInt" | "R32G32B32_UInt" | "R32G32B32_SInt" | "R16G16B16_SFloat" | "R32G32B32_SFloat" => f + 1,
            "R5G6B5_UNormPack16" => 70,
            "B5G6R5_UNormPack16" => 71,
            "RGB_PVRTC_2Bpp_SRGB" | "RGB_PVRTC_2Bpp_UNorm" | "RGB_PVRTC_4Bpp_SRGB" | "RGB_PVRTC_4Bpp_UNorm" => f + 4,
            "RGB_ETC_UNorm" => 124,
            "RGB_ETC2_SRGB" | "RGB_ETC2_UNorm" => f + 4,
            _ => f,
        };
        Ok(Some(Value::I32(target)))
    });
    on(vm, e, U, &["ComputeMipmapSize_Native_2D"], 3, true, |_, _, a| {
        Ok(Some(Value::I32(mip_size(a[2].as_i32()?, a[0].as_i32()?.max(1) as u32, a[1].as_i32()?.max(1) as u32, 1)?.min(u64::from(u32::MAX)) as u32 as i32)))
    });
    on(vm, e, U, &["ComputeMipmapSize_Native_3D"], 4, true, |_, _, a| {
        Ok(Some(Value::I32(mip_size(a[3].as_i32()?, a[0].as_i32()?.max(1) as u32, a[1].as_i32()?.max(1) as u32, a[2].as_i32()?.max(1) as u32)?.min(u64::from(u32::MAX)) as u32 as i32)))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traits_follow_the_format_names() {
        let t = traits(4).unwrap();
        assert!(t.srgb && t.norm && !t.signed);
        assert_eq!((t.color, t.alpha, t.block), (3, 1, (1, 1, 4)));
        let t = traits(78).unwrap();
        assert!(t.packed && t.bgr == false && t.block.2 == 4);
        assert_eq!(traits(59).unwrap().bgr, true);
        assert_eq!(traits(48).unwrap().half, true);
        assert_eq!(traits(101).unwrap().block, (4, 4, 16));
        assert_eq!(traits(97).unwrap().block, (4, 4, 8));
        assert_eq!(traits(140).unwrap().block, (12, 12, 16));
        assert_eq!(mip_size(8, 3, 3, 1).unwrap(), 36);
        assert_eq!(mip_size(97, 5, 5, 1).unwrap(), 32);
        assert_eq!(mip_size(117, 4, 4, 1).unwrap(), 32);
        assert!(traits(53).is_none());
    }
}


#[cfg(test)]
mod mip_boundaries {
    use super::*;

    #[test]
    fn no_format_has_no_storage_and_extreme_dimensions_do_not_wrap() {
        assert_eq!(mip_size(0, u32::MAX, u32::MAX, u32::MAX).unwrap(), 0);
        assert!(mip_size(52, u32::MAX, u32::MAX, u32::MAX).is_err());
        assert_eq!(mip_size(97, 5, 9, 2).unwrap(), 96);
    }
}
