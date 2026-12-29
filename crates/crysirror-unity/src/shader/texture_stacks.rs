// SPDX-License-Identifier: MPL-2.0
use super::{BTreeMap, ShaderInfo};

impl ShaderInfo {
    /// Win64 2021.3.33f1 UnityPlayer RVAs 4db17f..4dbc6b and 4dcea0.
    /// The serialized ShaderLab attributes determine membership even on a
    /// device without virtual-texture streaming. Procedural stacks declare
    /// capacity, not a list of texture properties.
    pub(crate) fn texture_stack(&self, index: i32) -> Option<(&str, i32)> {
        let property = self.properties.get(usize::try_from(index).ok()?)?;
        if property.ty != 4 {
            return None;
        }
        let mut stacks: BTreeMap<&str, Vec<Option<&str>>> = BTreeMap::new();
        for p in self.properties.iter().filter(|p| p.ty == 4) {
            for attr in &p.attributes {
                let Some(label) = attr.strip_prefix("TextureStack.") else {
                    continue;
                };
                // Only a single ASCII digit in a trailing "(n)" is special.
                let (name, slot) = match label.as_bytes() {
                    [prefix @ .., b'(', digit @ b'0'..=b'9', b')'] if !prefix.is_empty() => {
                        (&label[..prefix.len()], Some(usize::from(*digit - b'0')))
                    }
                    _ => (label, None),
                };
                let layers = stacks.entry(name).or_default();
                if let Some(i) = slot {
                    if i >= layers.len() {
                        layers.resize(i + 1, None);
                    }
                    layers[i] = Some(&p.name);
                } else {
                    layers.push(Some(&p.name));
                }
            }
        }
        stacks.into_iter().find_map(|(name, layers)| {
            let i = layers
                .iter()
                .position(|&v| v == Some(property.name.as_str()))?;
            Some((name, i32::try_from(i).ok()?))
        })
    }
}

#[cfg(test)]
pub(crate) fn stack_fields() -> super::Fields {
    use super::{Fields, Value::*};
    let props = [
        ("_Color", 0, "TextureStack.海"),
        ("_Albedo", 4, "TextureStack.海"),
        ("_Unused", 4, "TextureStack.海(2)"),
        ("_Ripples", 4, "TextureStack.海(2)"),
        ("_Normal", 4, "TextureStack.海"),
        ("_Outside", 4, "ProceduralTextureStack.Foam(1)"),
        ("_Foam", 4, "TextureStack.Foam(11)"),
        ("_Gloss", 4, "TextureStack.Gloss(1)"),
    ]
    .into_iter()
    .map(|(name, ty, attr)| {
        Struct(Fields(vec![
            ("m_Name".into(), String(name.into())),
            ("m_Type".into(), Int(ty)),
            (
                "m_Attributes".into(),
                Array(vec![String("NoScaleOffset".into()), String(attr.into())]),
            ),
        ]))
    })
    .collect();
    Fields(vec![(
        "m_ParsedForm".into(),
        Struct(Fields(vec![
            ("m_Name".into(), String("Stack probe".into())),
            (
                "m_PropInfo".into(),
                Struct(Fields(vec![("m_Props".into(), Array(props))])),
            ),
        ])),
    )])
}

#[test]
fn shaderlab_layers_follow_declared_slots_and_replacements() {
    let shader = ShaderInfo::decode(&stack_fields()).unwrap();
    for i in [-1, 0, 2, 5, 8, i32::MAX] {
        assert_eq!(shader.texture_stack(i), None, "index {i}");
    }
    for (i, name, layer) in [
        (1, "海", 0),
        (3, "海", 2),
        (4, "海", 3),
        (6, "Foam(11)", 0),
        (7, "Gloss", 1),
    ] {
        assert_eq!(shader.texture_stack(i), Some((name, layer)));
    }
}
