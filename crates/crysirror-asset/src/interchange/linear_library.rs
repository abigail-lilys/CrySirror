// SPDX-License-Identifier: MPL-2.0
//! Compact GLB encoder for the shared, meshless skeletal animation library.
//! Avoid building a JSON object tree per track; a clip's identical key
//! clocks or byte-identical value runs may reference one accessor. The
//! ordinary importer is unchanged.
use super::glb::{Channel, Document};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
struct Asset<'a> {
    version: &'static str,
    generator: &'a str,
}
#[derive(Serialize)]
struct Scene<'a> {
    nodes: &'a [usize],
}
#[derive(Serialize)]
struct Buffer {
    #[serde(rename = "byteLength")]
    byte_length: usize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    buffer: u8,
    byte_offset: usize,
    byte_length: usize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Accessor {
    buffer_view: usize,
    component_type: u16,
    count: usize,
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<[f32; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<[f32; 1]>,
}
#[derive(Serialize)]
struct Node<'a> {
    name: &'a str,
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    children: &'a [usize],
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Skin<'a> {
    joints: &'a [usize],
    inverse_bind_matrices: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    skeleton: Option<usize>,
}
#[derive(Serialize)]
struct Sampler {
    input: usize,
    output: usize,
    interpolation: &'static str,
}
#[derive(Serialize)]
struct Target {
    node: usize,
    path: &'static str,
}
#[derive(Serialize)]
struct Track {
    sampler: usize,
    target: Target,
}
#[derive(Serialize)]
struct Animation<'a> {
    name: &'a str,
    samplers: Vec<Sampler>,
    channels: Vec<Track>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Root<'a> {
    asset: Asset<'a>,
    scene: u8,
    scenes: [Scene<'a>; 1],
    nodes: Vec<Node<'a>>,
    buffers: [Buffer; 1],
    buffer_views: Vec<View>,
    accessors: Vec<Accessor>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skins: Vec<Skin<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    animations: Vec<Animation<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extras: Option<serde_json::Value>,
}

#[derive(Default)]
struct Writer {
    bin: Vec<u8>,
    views: Vec<View>,
    accessors: Vec<Accessor>,
    constant_runs: BTreeMap<(&'static str, usize, [u32; 4]), usize>,
}
impl Writer {
    fn floats<const N: usize>(&mut self, data: &[[f32; N]], kind: &'static str) -> Result<usize> {
        let offset = self.bin.len();
        let bytes = data
            .len()
            .checked_mul(N * size_of::<f32>())
            .ok_or_else(|| anyhow::anyhow!("animation buffer size overflow"))?;
        ensure!(
            bytes <= crate::MAX_IMPORT_BYTES.saturating_sub(offset),
            "animation buffer exceeds the import limit"
        );
        self.bin.reserve(bytes);
        for value in data.iter().flatten() {
            self.bin.extend_from_slice(&value.to_le_bytes());
        }
        let index = self.accessors.len();
        self.views.push(View {
            buffer: 0,
            byte_offset: offset,
            byte_length: bytes,
        });
        self.accessors.push(Accessor {
            buffer_view: index,
            component_type: 5126,
            count: data.len(),
            kind,
            min: None,
            max: None,
        });
        Ok(index)
    }

    fn values<const N: usize>(&mut self, data: &[[f32; N]], kind: &'static str) -> Result<usize> {
        // Original constant-op tracks expand to one equal value per key.
        // Keep every key and interpolator, but allow an identical run of
        // the same vector type and length to name that same accessor.
        if let Some(first) = data.first() {
            if data[1..]
                .iter()
                .all(|v| v.iter().zip(first).all(|(a, b)| a.to_bits() == b.to_bits()))
            {
                let value = std::array::from_fn(|i| first.get(i).map_or(0, |x| x.to_bits()));
                let key = (kind, data.len(), value);
                if let Some(&index) = self.constant_runs.get(&key) {
                    return Ok(index);
                }
                let index = self.floats(data, kind)?;
                self.constant_runs.insert(key, index);
                return Ok(index);
            }
        }
        self.floats(data, kind)
    }

    fn time(&mut self, data: &[f32]) -> Result<usize> {
        // A scalar accessor has exactly the same binary layout as [[f32; 1]].
        let index = self.floats(data.as_chunks::<1>().0, "SCALAR")?;
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        for &t in data {
            min = min.min(t);
            max = max.max(t);
        }
        self.accessors[index].min = Some([min]);
        self.accessors[index].max = Some([max]);
        Ok(index)
    }
}

pub(super) fn encode(doc: &Document) -> Result<Vec<u8>> {
    ensure!(
        doc.meshes.is_empty()
            && doc.mesh_distance_lods.is_empty()
            && doc.materials.is_empty()
            && doc.images.is_empty()
            && doc.image_uris.is_empty()
            && doc.dropped.is_empty()
            && doc.springs.is_empty()
            && doc
                .nodes
                .iter()
                .all(|n| n.mesh.is_none() && n.skin.is_none()),
        "not a meshless animation library"
    );
    let mut w = Writer::default();
    let nodes = doc
        .nodes
        .iter()
        .map(|n| Node {
            name: &n.name,
            translation: n.translation,
            rotation: n.rotation,
            scale: n.scale,
            children: &n.children,
        })
        .collect();
    let mut skins = Vec::with_capacity(doc.skins.len());
    for s in &doc.skins {
        ensure!(
            s.joints.len() == s.inverse_bind.len() && !s.joints.is_empty(),
            "skin joint count"
        );
        skins.push(Skin {
            joints: &s.joints,
            inverse_bind_matrices: w.floats(&s.inverse_bind, "MAT4")?,
            skeleton: s.skeleton,
        });
    }
    let mut animations = Vec::with_capacity(doc.animations.len());
    for a in &doc.animations {
        let mut first_clock: Option<(&[f32], usize)> = None;
        let mut samplers = Vec::with_capacity(a.tracks.len());
        let mut channels = Vec::with_capacity(a.tracks.len());
        for track in &a.tracks {
            if track.times.is_empty() {
                continue;
            }
            ensure!(track.tangents.is_none(), "not a linear animation library");
            let times = track.times.as_slice();
            let input = match first_clock {
                Some((clock, index))
                    if times.len() == clock.len()
                        && times
                            .iter()
                            .zip(clock)
                            .all(|(a, b)| a.to_bits() == b.to_bits()) =>
                {
                    index
                }
                Some(_) => w.time(times)?,
                None => {
                    let index = w.time(times)?;
                    first_clock = Some((times, index));
                    index
                }
            };
            let (path, count) = match &track.values {
                Channel::Translation(x) => ("translation", x.len()),
                Channel::Rotation(x) => ("rotation", x.len()),
                Channel::Scale(x) => ("scale", x.len()),
            };
            ensure!(count == times.len(), "animation key count");
            let output = match &track.values {
                Channel::Translation(x) | Channel::Scale(x) => w.values(x, "VEC3")?,
                Channel::Rotation(x) => w.values(x, "VEC4")?,
            };
            channels.push(Track {
                sampler: samplers.len(),
                target: Target {
                    node: track.node,
                    path,
                },
            });
            samplers.push(Sampler {
                input,
                output,
                interpolation: "LINEAR",
            });
        }
        if !channels.is_empty() {
            animations.push(Animation {
                name: &a.name,
                samplers,
                channels,
            });
        }
    }
    let root = Root {
        asset: Asset {
            version: "2.0",
            generator: &doc.generator,
        },
        scene: 0,
        scenes: [Scene { nodes: &doc.roots }],
        nodes,
        buffers: [Buffer {
            byte_length: w.bin.len(),
        }],
        buffer_views: w.views,
        accessors: w.accessors,
        skins,
        animations,
        extras: match &doc.joint_rig {
            Some(rig) => {
                rig.validate(doc.nodes.len())?;
                Some(serde_json::json!({ crate::interchange::JOINT_RIG_EXTRA: rig }))
            }
            None => None,
        },
    };
    super::glb::finish(serde_json::to_vec(&root)?, w.bin)
}

#[cfg(test)]
mod tests {
    use crate::interchange::glb::{Animation, Channel, Document, Node, Skin, Track};
    use crate::pbr::load_pbr;

    #[test]
    fn compact_linear_glb_reuses_only_bit_equal_clocks_and_preserves_channels() -> anyhow::Result<()>
    {
        let doc = Document {
            nodes: vec![Node::named("root"), Node::named("l_wrist")],
            roots: vec![0, 1],
            skins: vec![Skin {
                joints: vec![0, 1],
                inverse_bind: vec![glam::Mat4::IDENTITY.to_cols_array(); 2],
                skeleton: Some(0),
            }],
            animations: vec![Animation {
                name: "climb".into(),
                tracks: vec![
                    Track {
                        node: 0,
                        times: vec![0., 0.5, 1.],
                        values: Channel::Translation(vec![
                            [0., 0., 0.],
                            [0.25, 0., 0.],
                            [0.5, 0., 0.],
                        ]),
                        tangents: None,
                    },
                    Track {
                        node: 1,
                        times: vec![0., 0.5, 1.],
                        values: Channel::Rotation(vec![glam::Quat::IDENTITY.to_array(); 3]),
                        tangents: None,
                    },
                    Track {
                        node: 1,
                        times: vec![-0., 0.5, 1.],
                        values: Channel::Scale(vec![[0.95; 3], [1.; 3], [1.05; 3]]),
                        tangents: None,
                    },
                    Track {
                        node: 0,
                        times: vec![0., 1.5, 2.],
                        values: Channel::Rotation(vec![glam::Quat::IDENTITY.to_array(); 3]),
                        tangents: None,
                    },
                    Track {
                        node: 1,
                        times: vec![],
                        values: Channel::Scale(vec![]),
                        tangents: None,
                    },
                ],
            }],
            ..Default::default()
        };
        let old = doc.to_glb()?;
        let new = doc.to_linear_animation_library_glb()?;
        assert!(new.len() < old.len());
        let json_len = u32::from_le_bytes(new[12..16].try_into()?) as usize;
        let json: serde_json::Value = serde_json::from_slice(&new[20..20 + json_len])?;
        let samplers = &json["animations"][0]["samplers"];
        assert_eq!(samplers[0]["input"], samplers[1]["input"]);
        assert_ne!(samplers[0]["input"], samplers[2]["input"]);
        assert_ne!(samplers[1]["input"], samplers[3]["input"]);
        assert_eq!(samplers[1]["output"], samplers[3]["output"]);
        let load = |bytes: &[u8]| load_pbr(bytes, |_| anyhow::bail!("unexpected external asset"));
        let (old, new) = (load(&old)?, load(&new)?);
        assert_eq!(format!("{old:?}"), format!("{new:?}"));
        assert_eq!(
            new.animations[0].channels[2].times[0].to_bits(),
            (-0.0f32).to_bits()
        );
        Ok(())
    }

    #[test]
    fn compact_linear_glb_rejects_non_library_or_cubic_channels() {
        let mut doc = Document::default();
        doc.nodes.push(Node::named("root"));
        doc.roots.push(0);
        doc.animations.push(Animation {
            name: "cubic".into(),
            tracks: vec![Track {
                node: 0,
                times: vec![0.],
                values: Channel::Translation(vec![[0.; 3]]),
                tangents: Some((vec![[0.; 4]], vec![[0.; 4]])),
            }],
        });
        assert!(doc.to_glb().is_ok());
        assert!(doc.to_linear_animation_library_glb().is_err());
        doc.animations[0].tracks[0].tangents = None;
        doc.nodes[0].mesh = Some(0);
        assert!(doc.to_linear_animation_library_glb().is_err());
    }
}
