// SPDX-License-Identifier: MPL-2.0
//! UIR vertices of each release, decoded through their vertex declaration.
//! TexCoord 1..: 2020 {clip/transform pages, ids + type, opacity page + SVG
//! setting}; 2021 {pages, ids, flags, opacity/colour pages, circle, texture};
//! 2022.3 adds the gradient setting index before the circle; 6000.3 widens
//! TexCoord0 with a layout coordinate. 6000.7 packs {clip, element, colour,
//! flags, texture, gradient} as 16-bit values into four integers.
use crate::native::{Engine, R, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Vec2, Vec3, Vec4};

const POSITION: i32 = 0;
const COLOR: i32 = 3;
const UV: i32 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Float,
    Byte,
    Int,
}

#[derive(Clone)]
pub(super) struct Declaration {
    attributes: Vec<(i32, Format, usize, usize)>,
    pub stride: usize,
    form: Form,
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Early2019,
    R2019,
    R2020,
    R2021,
    Packed,
}

/// A record of the shader-info texture: a page of 32 × 8 entries by position
/// or, from 6000.7, by index into its table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Entry {
    At([u8; 2], u8),
    Id(u16),
}

impl Entry {
    pub fn index(self) -> usize {
        match self {
            Self::At(_, id) => id.into(),
            Self::Id(id) => id.into(),
        }
    }
}

/// How a vertex is coloured, common to the releases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Solid,
    Text,
    /// The atlas or the element's own texture, in normalized coordinates.
    Textured { custom: bool },
    /// The dynamic atlas, in texels.
    Dynamic,
    Gradient,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Decoded {
    pub position: Vec3,
    pub tint: Vec4,
    pub uv: Vec2,
    pub kind: Kind,
    pub transform: Entry,
    /// 6000.7: the element record names transform, opacity and offset.
    pub element: Option<Entry>,
    pub mask: bool,
    /// `None` is the infinite rectangle.
    pub clip: Option<Entry>,
    /// `None` when opaque.
    pub opacity: Option<Entry>,
    /// The entry replacing the tint, or a text's settings.
    pub color: Option<Entry>,
    pub bold: bool,
    /// Positions in the outer and inner unit circle's space.
    pub arc: Option<[f32; 4]>,
    pub texture: f32,
    /// Row of a gradient's settings.
    pub gradient: u16,
}

impl Declaration {
    // 2019.1 and 2019.2 use float indices and flags at the same offsets
    // where 2019.3 begins packing page addresses. Both layouts are 36 bytes.
    pub fn legacy_2019(stride: usize) -> R<Self> {
        if stride != 36 {
            return Err(host("expected a 36-byte UIR.Vertex"));
        }
        Ok(Self {
            attributes: vec![
                (POSITION, Format::Float, 3, 0), (COLOR, Format::Byte, 4, 12),
                (UV, Format::Float, 2, 16), (UV + 1, Format::Float, 3, 24),
            ],
            stride,
            form: Form::Early2019,
        })
    }

    /// 36 bytes: position, tint, uv, pages, ids + type, opacity.
    pub fn fixed_2019(stride: usize) -> Self {
        Self {
            attributes: vec![(POSITION, Format::Float, 3, 0), (COLOR, Format::Byte, 4, 12), (UV, Format::Float, 2, 16), (UV + 1, Format::Byte, 4, 24), (UV + 2, Format::Byte, 4, 28)],
            stride: stride.max(36),
            form: Form::R2019,
        }
    }

    pub fn read(e: &Engine, vm: &mut Runtime, array: &Value) -> R<Self> {
        let mut attributes = Vec::new();
        let mut offset = 0;
        for item in vm.array_values(array)? {
            let fields = e.layouts.read(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", &item)?;
            let [attribute, format, dimension, stream] = fields[..] else {
                return Err(host("VertexAttributeDescriptor layout"));
            };
            let (format, size) = match format as i32 {
                0 => (Format::Float, 4),
                2 => (Format::Byte, 1),
                10 => (Format::Int, 4),
                other => return Err(host(format!("UIR vertex attribute format {other}"))),
            };
            if stream != 0. {
                return Err(host("UIR draws use one vertex stream"));
            }
            attributes.push((attribute as i32, format, dimension as usize, offset));
            offset += size * dimension as usize;
        }
        let form = if attributes.iter().any(|a| a.1 == Format::Int) {
            Form::Packed
        } else if attributes.iter().any(|a| a.0 == UV + 4) { Form::R2021 } else { Form::R2020 };
        Ok(Self { attributes, stride: offset, form })
    }

    fn floats<const N: usize>(&self, vertex: &[u8], attribute: i32) -> Option<[f32; N]> {
        let &(_, _, _, at) = self.attributes.iter().find(|a| a.0 == attribute && a.1 == Format::Float && a.2 >= N)?;
        let bytes = vertex.get(at..at + 4 * N)?;
        Some(std::array::from_fn(|i| f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())))
    }

    fn bytes(&self, vertex: &[u8], attribute: i32) -> Option<[u8; 4]> {
        let &(_, _, _, at) = self.attributes.iter().find(|a| a.0 == attribute && a.1 == Format::Byte && a.2 == 4)?;
        vertex.get(at..at + 4)?.try_into().ok()
    }

    /// The four-component (circle) or single (texture id) attribute that
    /// follows the byte vectors.
    fn trailing<const N: usize>(&self, vertex: &[u8]) -> Option<[f32; N]> {
        let attribute = self.attributes.iter().find(|a| a.0 > UV && a.1 == Format::Float && a.2 == N)?.0;
        self.floats(vertex, attribute)
    }

    fn packed(&self, vertex: &[u8]) -> Option<Decoded> {
        let &(attribute, _, _, at) = self.attributes.iter().find(|a| a.1 == Format::Int && a.2 == 4)?;
        let bytes = vertex.get(at..at + 16)?;
        let [clip, element, color, _, flags, texture, gradient, _]: [u16; 8] = std::array::from_fn(|i| u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]));
        let circle = self.floats::<4>(vertex, attribute + 1)?;
        let kind = match flags & 7 {
            1 => Kind::Text,
            2 => Kind::Textured { custom: true },
            3 => Kind::Dynamic,
            4 => Kind::Gradient,
            _ => Kind::Solid,
        };
        let text = kind == Kind::Text;
        Some(Decoded {
            position: self.floats::<3>(vertex, POSITION)?.into(),
            tint: Vec4::from(self.bytes(vertex, COLOR)?.map(f32::from)) / 255.,
            uv: self.floats::<2>(vertex, UV)?.into(),
            kind,
            transform: Entry::Id(0),
            element: Some(Entry::Id(element)),
            mask: flags & 0x40 != 0,
            clip: (clip != 0).then_some(Entry::Id(clip)),
            opacity: None,
            color: (if text { color != 0 } else { flags & 0x10 != 0 }).then_some(Entry::Id(color)),
            // The weight of a glyph: a quarter, or half when bold.
            bold: text && circle[0] > 0.375,
            arc: (flags & 8 != 0).then(|| arc(circle)),
            texture: texture.into(),
            gradient,
        })
    }

    pub fn decode(&self, vertex: &[u8]) -> Option<Decoded> {
        if self.form == Form::Packed {
            return self.packed(vertex);
        }
        if self.form == Form::Early2019 {
            let [transform, clip, flags] = self.floats::<3>(vertex, UV + 1)?;
            let index = |v: f32| (v.fract() == 0. && (0.0..=u16::MAX as f32).contains(&v))
                .then_some(Entry::Id(v as u16));
            let position = Vec3::from(self.floats::<3>(vertex, POSITION)?);
            let kind = match flags {
                0. => Kind::Solid,
                1. => Kind::Text,
                2. => Kind::Textured { custom: false },
                3. => Kind::Textured { custom: true },
                // The edge and SVG shaders require separate coverage and
                // gradient data. Don't decode them as an ordinary image.
                _ => return None,
            };
            return Some(Decoded {
                position,
                tint: Vec4::from(self.bytes(vertex, COLOR)?.map(f32::from)) / 255.,
                uv: self.floats::<2>(vertex, UV)?.into(),
                kind,
                transform: index(transform)?,
                clip: index(clip),
                mask: position.z > 0.99,
                element: None, opacity: None, color: None, bold: false,
                arc: None, texture: 0., gradient: 0,
            });
        }
        let pages = self.bytes(vertex, UV + 1)?;
        let ids = self.bytes(vertex, UV + 2)?;
        let clip_slot = |id: u8| (pages[2..] != [0, 4] || id != 0).then_some(Entry::At([pages[2], pages[3]], id));
        // Entry 0 of page (1, 4) is the opaque entry.
        let entry = |page: [u8; 2], id: u8| (page != [1, 4] || id != 0).then_some(Entry::At(page, id));
        let position = Vec3::from(self.floats::<3>(vertex, POSITION)?);
        let mut out = Decoded {
            position,
            tint: Vec4::from(self.bytes(vertex, COLOR)?.map(f32::from)) / 255.,
            uv: self.floats::<2>(vertex, UV)?.into(),
            kind: Kind::Solid,
            transform: Entry::At([pages[0], pages[1]], ids[0]),
            element: None,
            mask: position.z > 0.99,
            clip: None,
            opacity: None,
            color: None,
            bold: false,
            arc: None,
            texture: 0.,
            gradient: 0,
        };
        match self.form {
            Form::Early2019 => unreachable!("decoded float attributes above"),
            Form::R2019 => out.kind = if ids[3] == 1 { Kind::Text } else { Kind::Textured { custom: false } },
            Form::R2020 => {
                let opacity = self.bytes(vertex, UV + 3)?;
                out.clip = clip_slot(ids[1]);
                out.opacity = entry([opacity[0], opacity[1]], ids[2]);
                out.gradient = u16::from_be_bytes([opacity[2], opacity[3]]);
                out.kind = match ids[3] {
                    1 => Kind::Text,
                    2 | 3 => Kind::Textured { custom: false },
                    4 => Kind::Textured { custom: true },
                    8 | 9 => Kind::Gradient,
                    // 5–7 mark the antialiasing edges of solid shapes.
                    _ => Kind::Solid,
                };
            }
            Form::R2021 => {
                let flags = self.bytes(vertex, UV + 3)?;
                let other = self.bytes(vertex, UV + 4)?;
                out.clip = clip_slot(ids[1]);
                out.opacity = entry([other[0], other[1]], ids[2]);
                out.kind = match flags[0] {
                    1 => Kind::Text,
                    2 => Kind::Textured { custom: true },
                    3 => Kind::Dynamic,
                    4 => Kind::Gradient,
                    _ => Kind::Solid,
                };
                out.bold = out.kind == Kind::Text && flags[1] != 0;
                // An attribute of its own, or the unused colour page.
                let row = self.bytes(vertex, UV + 5).unwrap_or([other[2], other[3], 0, 0]);
                out.gradient = u16::from_be_bytes([row[0], row[1]]);
                let settings = Entry::At([other[2], other[3]], ids[3]);
                // Text always names its settings; page (1, 0) entry 0 is the default.
                let default = out.kind == Kind::Text && settings == Entry::At([1, 0], 0) && flags[3] == 0;
                out.color = ((out.kind == Kind::Text || flags[3] != 0) && !default).then_some(settings);
                if flags[2] != 0 {
                    out.arc = self.trailing::<4>(vertex).map(arc);
                }
                out.texture = self.trailing::<1>(vertex).map_or(0., |t| t[0]);
            }
            Form::Packed => return None,
        }
        Some(out)
    }
}

/// Tessellation.kUnusedArc is -9999.9.
fn arc(c: [f32; 4]) -> [f32; 4] {
    let used = |a: f32, b: f32| a > -9999. && b > -9999.;
    let outer = if used(c[0], c[1]) { [c[0], c[1]] } else { crysirror_scene::projected_mesh::NO_OUTER_ARC };
    let inner = if used(c[2], c[3]) { [c[2], c[3]] } else { crysirror_scene::projected_mesh::NO_INNER_ARC };
    [outer[0], outer[1], inner[0], inner[1]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declaration_2021() -> Declaration {
        let mut attributes = vec![(POSITION, Format::Float, 3, 0), (COLOR, Format::Byte, 4, 12), (UV, Format::Float, 2, 16)];
        attributes.extend((1..5).map(|i| (UV + i, Format::Byte, 4, 20 + 4 * i as usize)));
        attributes.extend([(UV + 5, Format::Float, 4, 40), (UV + 6, Format::Float, 1, 56)]);
        Declaration { attributes, stride: 60, form: Form::R2021 }
    }

    #[test]
    fn a_2021_vertex_names_its_slots_and_circles() {
        let declaration = declaration_2021();
        let mut v = Vec::new();
        for f in [1f32, 2., 0.] {
            v.extend(f.to_le_bytes());
        }
        v.extend([255, 0, 0, 255]);
        for f in [3f32, 4.] {
            v.extend(f.to_le_bytes());
        }
        v.extend([0, 0, 0, 4]); // transform and clip pages
        v.extend([2, 5, 7, 0]); // transform, clip, opacity, colour
        v.extend([3, 0, 1, 0]); // dynamic atlas, arc
        v.extend([1, 4, 0, 0]);
        for f in [0.5f32, 0.25, -9999.9, -9999.9, 6.] {
            v.extend(f.to_le_bytes());
        }
        assert_eq!(v.len(), declaration.stride);
        let d = declaration.decode(&v).unwrap();
        assert_eq!((d.transform, d.clip, d.opacity, d.color), (Entry::At([0, 0], 2), Some(Entry::At([0, 4], 5)), Some(Entry::At([1, 4], 7)), None));
        assert_eq!((d.kind, d.texture), (Kind::Dynamic, 6.));
        assert_eq!(d.arc, Some([0.5, 0.25, 2., 0.]));
        assert_eq!((d.position, d.uv), (Vec3::new(1., 2., 0.), Vec2::new(3., 4.)));
    }
}
