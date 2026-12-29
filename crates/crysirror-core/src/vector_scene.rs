//! Device-free vector scenes. Brushes, groups, masks and filters are engine
//! operations; compatibility VMs only translate their own drawing commands.
use crate::{Error, Result, image_processing::ImageResource};
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathCommand {
    Move {
        to: [f32; 2],
    },
    Line {
        to: [f32; 2],
    },
    Quad {
        control: [f32; 2],
        to: [f32; 2],
    },
    Cubic {
        control1: [f32; 2],
        control2: [f32; 2],
        to: [f32; 2],
    },
    Close,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorSpread {
    Pad,
    Repeat,
    Reflect,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorGradientStop {
    pub offset: f32,
    pub color: [u8; 4],
}
/// GDI+-style wrap of a texture or tiled gradient. Flip modes mirror every
/// other tile on the named axis; `Clamp` leaves outside the tile transparent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorWrap {
    Tile,
    TileFlipX,
    TileFlipY,
    TileFlipXy,
    Clamp,
}
/// Two-colour 8x8 hatch patterns aligned to the destination pixel grid.
/// Rows are stored MSB-first (bit 7 is the leftmost column).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorHatch {
    Horizontal,
    Vertical,
    ForwardDiagonal,
    BackwardDiagonal,
    Cross,
    DiagonalCross,
    Pattern([u8; 8]),
}
impl VectorHatch {
    pub const fn rows(self) -> [u8; 8] {
        match self {
            Self::Pattern(rows) => rows,
            Self::Horizontal => [0, 0, 0, 0, 0, 0, 0, 0xff],
            Self::Vertical => [0x80; 8],
            Self::ForwardDiagonal => [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80],
            Self::BackwardDiagonal => [0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x01],
            Self::Cross => [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0xff],
            Self::DiagonalCross => [0x81, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x81],
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorBrush {
    Solid {
        color: [u8; 4],
    },
    LinearGradient {
        start: [f32; 2],
        end: [f32; 2],
        stops: Vec<VectorGradientStop>,
        spread: VectorSpread,
        transform: [f32; 6],
    },
    RadialGradient {
        center: [f32; 2],
        focal: [f32; 2],
        radius: f32,
        stops: Vec<VectorGradientStop>,
        spread: VectorSpread,
        transform: [f32; 6],
    },
    Bitmap {
        id: u32,
        transform: [f32; 6],
        spread: VectorSpread,
        smoothing: bool,
    },
    /// Device-aligned two-colour hatch.
    Hatch {
        style: VectorHatch,
        fore: [u8; 4],
        back: [u8; 4],
    },
    /// A sub-rectangle `source` (x, y, w, h in bitmap pixels) of a bitmap,
    /// tiled per `wrap`; `transform` maps tile space to path space.
    Texture {
        id: u32,
        source: [f32; 4],
        wrap: VectorWrap,
        transform: [f32; 6],
        smoothing: bool,
    },
    /// Fan gradient from `center` to a closed boundary polygon. Each boundary
    /// vertex has a surround colour (the last is repeated). `t` is 0 on the
    /// boundary and 1 at the centre. `blend` (position, factor) pairs remap `t`
    /// before mixing surround→centre colours; `preset` stops replace both
    /// colours. `focus` scales the solid-centre region (0 = a single point).
    PathGradient {
        points: Vec<[f32; 2]>,
        center: [f32; 2],
        center_color: [u8; 4],
        surround: Vec<[u8; 4]>,
        focus: f32,
        /// Vertical scale of the inner boundary, defaulting to the horizontal one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus_y: Option<f32>,
        #[serde(default)]
        gamma: bool,
        #[serde(default)]
        blend: Vec<[f32; 2]>,
        #[serde(default)]
        preset: Vec<VectorGradientStop>,
        wrap: VectorWrap,
        transform: [f32; 6],
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorLineCap {
    Butt,
    Round,
    Square,
    /// Isosceles triangle reaching half the width beyond the end point.
    Triangle,
}
/// Line-end decoration. Plain caps extend the stroke; anchors are shapes
/// centred on (or, for arrows, pointing at) the end point, sized from the
/// stroke width: square/diamond reach `width` from the centre, the round
/// anchor has radius `width`, and the arrow anchor's sides are
/// `4·width/√3` long at ±30°.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorEndCap {
    Flat,
    Square,
    Round,
    Triangle,
    SquareAnchor,
    RoundAnchor,
    DiamondAnchor,
    ArrowAnchor,
    /// Adjustable arrow: tip at the end point, base `height` back and
    /// `width` wide (both in path units); `middle_inset` pulls the base
    /// centre towards the tip. Unfilled arrows are stroked with the pen.
    Arrow {
        width: f32,
        height: f32,
        middle_inset: f32,
        filled: bool,
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorLineJoin {
    /// Sharp corner, bevelled when the miter limit is exceeded.
    Miter,
    Round,
    Bevel,
    /// Sharp corner, cut at the miter limit when it is exceeded.
    MiterClip,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorStroke {
    pub brush: VectorBrush,
    pub width: f32,
    /// Cap of every dash end, and of figure ends without explicit caps.
    pub cap: VectorLineCap,
    pub join: VectorLineJoin,
    pub miter_limit: f32,
    /// Alternating on/off lengths in path units (empty for solid lines).
    #[serde(default)]
    pub dash: Vec<f32>,
    #[serde(default)]
    pub dash_offset: f32,
    #[serde(default)]
    pub start_cap: Option<VectorEndCap>,
    #[serde(default)]
    pub end_cap: Option<VectorEndCap>,
    /// Draw closed figures entirely inside their fill (GDI+ inset pens).
    #[serde(default)]
    pub inset: bool,
    /// Place the full width outside a closed figure.
    #[serde(default)]
    pub outset: bool,
    /// Signed alignment in path coordinates. -1 selects the left side,
    /// 1 the right side and 0 uses the ordinary centre/inset/outset rule.
    #[serde(default)]
    pub side: i8,
    /// Normalized start/end pairs across the pen, from outside to inside.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compound: Vec<f32>,
    /// Device-pixel minimum: thinner strokes are drawn one pixel wide.
    #[serde(default)]
    pub min_device_width: f32,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorBlend {
    SourceOver,
    Multiply,
    Screen,
    Lighten,
    Darken,
    Difference,
    Add,
    Subtract,
    Invert,
    Alpha,
    Erase,
    Overlay,
    HardLight,
    /// Porter-Duff exclusive union.
    Xor,
    /// Bitwise three-input raster operation over pattern, source and destination.
    RasterOp { table: u8, pattern: [u8; 3] },
}
/// Straight, normalized RGBA. Additions are normalized units, not byte values.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorColorTransform {
    pub multiply: [f32; 4],
    pub add: [f32; 4],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorFilter {
    /// Separable, transparent-border box blur over premultiplied channels.
    BoxBlur { radius: [u16; 2], passes: u8 },
    /// Row-major normalized RGBA 4x5 matrix, applied to straight channels.
    ColorMatrix { matrix: [f32; 20] },
    DropShadow {
        offset: [i32; 2],
        color: [u8; 4],
        blur: [u16; 2],
        passes: u8,
        strength: f32,
        inner: bool,
        knockout: bool,
        hide_object: bool,
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorMaskKind {
    Alpha,
    Luminance,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorMask {
    pub nodes: Vec<VectorNode>,
    pub kind: VectorMaskKind,
    pub invert: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorNode {
    Path {
        commands: Vec<PathCommand>,
        transform: [f32; 6],
        fill: Option<VectorBrush>,
        stroke: Option<VectorStroke>,
        even_odd: bool,
        /// False rasterizes coverage without antialiasing.
        #[serde(default = "antialias_default")]
        anti_alias: bool,
    },
    Bitmap {
        id: u32,
        transform: [f32; 6],
        smoothing: bool,
        opacity: f32,
    },
    /// Isolated group. The order is child drawing, color transform, filters,
    /// clip/mask, opacity and blend into its parent. Coordinates are inherited.
    Group {
        nodes: Vec<VectorNode>,
        transform: [f32; 6],
        opacity: f32,
        blend: VectorBlend,
        color_transform: Option<VectorColorTransform>,
        filters: Vec<VectorFilter>,
        clip: Option<[f32; 4]>,
        mask: Option<VectorMask>,
    },
}
#[derive(Clone, Debug)]
pub struct VectorSceneSpec {
    pub size: [u32; 2],
    pub clear: [u8; 4],
    pub bitmaps: BTreeMap<u32, Arc<dyn ImageResource>>,
    pub nodes: Vec<VectorNode>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct VectorSceneBudget {
    pub nodes: usize,
    pub path_commands: usize,
    pub depth: usize,
    pub bitmap_bytes: usize,
}
fn antialias_default() -> bool {
    true
}
fn finite(values: &[f32]) -> bool {
    values
        .iter()
        .all(|n| n.is_finite() && n.abs() <= 1_000_000.0)
}
fn invertible(m: &[f32; 6]) -> bool {
    finite(m) && (m[0] * m[3] - m[1] * m[2]).abs() > 1e-12
}
fn opacity(n: f32) -> bool {
    n.is_finite() && (0.0..=1.0).contains(&n)
}
fn bad() -> Error {
    Error::Invalid("vector scene geometry or paint")
}
impl VectorSceneSpec {
    pub fn validate(&self) -> Result<VectorSceneBudget> {
        if self.size.iter().any(|n| *n == 0 || *n > 16384)
            || u64::from(self.size[0]) * u64::from(self.size[1]) > 16 * 1024 * 1024
            || self.bitmaps.len() > 1024
        {
            return Err(Error::Limit("vector scene resource budget"));
        }
        let mut budget = VectorSceneBudget::default();
        for image in self.bitmaps.values() {
            let [w, h] = image.size();
            let bytes = u64::from(w) * u64::from(h) * 4;
            if w == 0 || h == 0 || bytes > 64 * 1024 * 1024 {
                return Err(Error::Limit("vector bitmap bytes"));
            }
            budget.bitmap_bytes = budget
                .bitmap_bytes
                .checked_add(bytes as usize)
                .ok_or(Error::Limit("vector bitmap budget"))?;
        }
        let sizes = self
            .bitmaps
            .iter()
            .map(|(id, image)| (*id, image.size()))
            .collect();
        validate_nodes_into(&self.nodes, &sizes, &mut budget)?;
        Ok(budget)
    }
}
/// Validate nodes against bitmap ids and their sizes, without resources.
/// Shared by scenes and by single-image draw effects.
pub fn validate_nodes(
    nodes: &[VectorNode],
    bitmaps: &BTreeMap<u32, [u32; 2]>,
) -> Result<VectorSceneBudget> {
    let mut budget = VectorSceneBudget::default();
    validate_nodes_into(nodes, bitmaps, &mut budget)?;
    Ok(budget)
}
fn validate_nodes_into(
    nodes: &[VectorNode],
    bitmaps: &BTreeMap<u32, [u32; 2]>,
    budget: &mut VectorSceneBudget,
) -> Result<()> {
        fn brush(b: &VectorBrush, scene: &BTreeMap<u32, [u32; 2]>) -> Result<()> {
            let gradient = |stops: &[VectorGradientStop]| -> Result<()> {
                if !(2..=64).contains(&stops.len())
                    || stops.iter().any(|s| !opacity(s.offset))
                    || stops.windows(2).any(|v| v[0].offset > v[1].offset)
                {
                    return Err(bad());
                }
                Ok(())
            };
            match b {
                VectorBrush::Solid { .. } => {}
                VectorBrush::Bitmap { id, transform, .. } => {
                    if !scene.contains_key(id) || !invertible(transform) {
                        return Err(bad());
                    }
                }
                VectorBrush::LinearGradient {
                    start,
                    end,
                    stops,
                    transform,
                    ..
                } => {
                    if !finite(start) || !finite(end) || !invertible(transform) || start == end {
                        return Err(bad());
                    }
                    gradient(stops)?;
                }
                VectorBrush::Hatch { .. } => {}
                VectorBrush::Texture {
                    id,
                    source,
                    transform,
                    ..
                } => {
                    let Some(size) = scene.get(id) else {
                        return Err(bad());
                    };
                    let [w, h] = *size;
                    if !invertible(transform)
                        || !finite(source)
                        || source[0] < 0.0
                        || source[1] < 0.0
                        || source[2] < 1.0
                        || source[3] < 1.0
                        || source[0] + source[2] > w as f32 + 0.001
                        || source[1] + source[3] > h as f32 + 0.001
                    {
                        return Err(bad());
                    }
                }
                VectorBrush::PathGradient {
                    points,
                    center,
                    surround,
                    focus,
                    focus_y,
                    blend,
                    preset,
                    transform,
                    ..
                } => {
                    if !(2..=4096).contains(&points.len())
                        || points.iter().any(|p| !finite(p))
                        || !finite(center)
                        || surround.is_empty()
                        || surround.len() > points.len()
                        || !opacity(*focus) || focus_y.is_some_and(|y| !opacity(y))
                        || blend.len() > 256
                        || blend.iter().any(|b| !opacity(b[0]) || !opacity(b[1]))
                        || blend.windows(2).any(|v| v[0][0] > v[1][0])
                        || !invertible(transform)
                    {
                        return Err(bad());
                    }
                    if !preset.is_empty() {
                        gradient(preset)?;
                    }
                }
                VectorBrush::RadialGradient {
                    center,
                    focal,
                    radius,
                    stops,
                    transform,
                    ..
                } => {
                    if !finite(center)
                        || !finite(focal)
                        || !invertible(transform)
                        || !radius.is_finite()
                        || !(0.0001..=1_000_000.0).contains(radius)
                    {
                        return Err(bad());
                    }
                    gradient(stops)?;
                }
            }
            Ok(())
        }
        fn visit(
            nodes: &[VectorNode],
            depth: usize,
            scene: &BTreeMap<u32, [u32; 2]>,
            budget: &mut VectorSceneBudget,
        ) -> Result<()> {
            if depth > 32 {
                return Err(Error::Limit("vector scene group depth"));
            }
            budget.depth = budget.depth.max(depth);
            for node in nodes {
                budget.nodes += 1;
                if budget.nodes > 4096 {
                    return Err(Error::Limit("vector scene nodes"));
                }
                match node {
                    VectorNode::Path {
                        commands,
                        transform,
                        fill,
                        stroke,
                        ..
                    } => {
                        if commands.is_empty()
                            || commands.len() > 8192
                            || !matches!(commands.first(), Some(PathCommand::Move { .. }))
                            || !finite(transform)
                            || fill.is_none() && stroke.is_none()
                        {
                            return Err(bad());
                        }
                        budget.path_commands += commands.len();
                        if budget.path_commands > 262144 {
                            return Err(Error::Limit("vector path commands"));
                        }
                        for command in commands {
                            let valid = match command {
                                PathCommand::Move { to } | PathCommand::Line { to } => finite(to),
                                PathCommand::Quad { control, to } => finite(control) && finite(to),
                                PathCommand::Cubic {
                                    control1,
                                    control2,
                                    to,
                                } => finite(control1) && finite(control2) && finite(to),
                                PathCommand::Close => true,
                            };
                            if !valid {
                                return Err(bad());
                            }
                        }
                        if let Some(fill) = fill {
                            brush(fill, scene)?;
                        }
                        if let Some(s) = stroke {
                            let cap_ok = |c: &Option<VectorEndCap>| match c {
                                Some(VectorEndCap::Arrow {
                                    width,
                                    height,
                                    middle_inset,
                                    ..
                                }) => {
                                    finite(&[*width, *height, *middle_inset])
                                        && *width >= 0.0
                                        && *height >= 0.0
                                }
                                _ => true,
                            };
                            if !s.width.is_finite()
                                || !(0.0..=1024.0).contains(&s.width)
                                || !s.miter_limit.is_finite()
                                || !(1.0..=1024.0).contains(&s.miter_limit)
                                || (s.inset && s.outset)
                                || !(-1..=1).contains(&s.side)
                                || (s.side != 0 && (s.inset || s.outset))
                                || s.compound.len() > 64
                                || s.compound.len() % 2 != 0
                                || s.compound.iter().any(|x| !opacity(*x))
                                || s.compound.windows(2).any(|v| v[0] > v[1])
                                || s.compound.chunks_exact(2).any(|v| v[0] == v[1])
                                || s.dash.len() > 64
                                || s.dash.len() % 2 != 0
                                || s.dash.iter().any(|d| !d.is_finite() || *d <= 0.0 || *d > 1_000_000.0)
                                || !s.dash_offset.is_finite()
                                || !s.min_device_width.is_finite()
                                || !(0.0..=16.0).contains(&s.min_device_width)
                                || !cap_ok(&s.start_cap)
                                || !cap_ok(&s.end_cap)
                            {
                                return Err(bad());
                            }
                            brush(&s.brush, scene)?;
                        }
                    }
                    VectorNode::Bitmap {
                        id,
                        transform,
                        opacity: a,
                        ..
                    } => {
                        if !scene.contains_key(id) || !finite(transform) || !opacity(*a) {
                            return Err(bad());
                        }
                    }
                    VectorNode::Group {
                        nodes,
                        transform,
                        opacity: a,
                        color_transform,
                        filters,
                        clip,
                        mask,
                        ..
                    } => {
                        if !finite(transform) || !opacity(*a) || filters.len() > 16 {
                            return Err(bad());
                        }
                        if let Some(c) = color_transform {
                            if !finite(&c.multiply) || !finite(&c.add) {
                                return Err(bad());
                            }
                        }
                        if let Some(rect) = clip {
                            if !finite(rect) || rect[2] < 0.0 || rect[3] < 0.0 {
                                return Err(bad());
                            }
                        }
                        for f in filters {
                            match f {
                                VectorFilter::BoxBlur { radius, passes }
                                | VectorFilter::DropShadow {
                                    blur: radius,
                                    passes,
                                    ..
                                } => {
                                    if radius.iter().any(|r| *r > 128) || !(1..=4).contains(passes)
                                    {
                                        return Err(bad());
                                    }
                                }
                                VectorFilter::ColorMatrix { matrix } => {
                                    if !finite(matrix) {
                                        return Err(bad());
                                    }
                                }
                            }
                            if let VectorFilter::DropShadow {
                                offset, strength, ..
                            } = f
                            {
                                if offset.iter().any(|n| n.unsigned_abs() > 65536)
                                    || !strength.is_finite()
                                    || !(0.0..=16.0).contains(strength)
                                {
                                    return Err(bad());
                                }
                            }
                        }
                        visit(nodes, depth + 1, scene, budget)?;
                        if let Some(mask) = mask {
                            visit(&mask.nodes, depth + 1, scene, budget)?;
                        }
                    }
                }
            }
            Ok(())
        }
    visit(nodes, 0, bitmaps, budget)
}
