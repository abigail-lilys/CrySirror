// SPDX-License-Identifier: MPL-2.0
//! Retained device-free vector draws. Keep the drawing transform in each
//! command and apply the current view once, at replay. EMF+ is the native
//! interchange format. Older PNG records remain readable.
mod emf;

/// Text layout request from a metafile. Font names are hints for the
/// owning client's font library, never host paths.
pub struct MetafileText {
    pub family: String,
    pub text: String,
    pub em: f32,
    pub style: u32,
    pub bounds: [f32; 4],
    pub alignment: [u32; 2],
    pub no_wrap: bool,
    pub rtl: bool,
    pub vertical: bool,
    pub driver: Option<DriverGlyphs>,
}
/// DrawDriverString may carry raw font glyph indices, including values
/// that would not be valid UTF-16. Only the cmap variant uses characters.
pub struct DriverGlyphs {
    pub values: Vec<u16>,
    pub positions: Vec<[f32; 2]>,
    pub cmap: bool,
    pub realized: bool,
    pub matrix: Affine2,
}
pub struct MetafileOutlines {
    pub commands: Vec<crysirror_core::vector_scene::PathCommand>,
    pub origin: [f32; 2],
    pub embolden: f32,
}
pub type MetafileLayout<'a> = dyn Fn(MetafileText) -> Result<MetafileOutlines> + 'a;

use crate::{
    effects::ImageEffect,
    vector_geometry::{Affine2, IDENTITY, append_affine, invert_affine},
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    image_processing::{IMAGE_GRAPH_MAX_DEPTH, ImageInput},
    vector_scene::{VectorNode, validate_nodes},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_BYTES: usize = 32 << 20;
const MAX_NODES: usize = 16384;
const MAX_COMMANDS: usize = 262144;
const CHUNK: &[u8; 4] = b"cvRC";

#[derive(Clone)]
struct Pass {
    copies: BTreeSet<usize>,
    raster: BTreeMap<usize, crysirror_core::vector_scene::VectorBlend>,
    clips: BTreeMap<usize, emf::Region>,
    nodes: Vec<VectorNode>,
    source: Option<ImageInput>,
}
impl Pass {
    fn replay_nodes(&self) -> Result<Vec<VectorNode>> {
        let mut nodes = Vec::with_capacity(self.nodes.len() + self.copies.len());
        for (index, node) in self.nodes.iter().enumerate() {
            let clip = self.clips.get(&index);
            if self.copies.contains(&index) {
                emf::source_copy(node, clip, &mut nodes)?;
            } else {
                let node = match clip {
                    Some(region) => region.apply(node.clone())?,
                    None => node.clone(),
                };
                nodes.push(if let Some(&blend) = self.raster.get(&index) {
                    VectorNode::Group {
                        nodes: vec![node],
                        blend,
                        transform: IDENTITY,
                        opacity: 1.,
                        color_transform: None,
                        filters: vec![],
                        clip: None,
                        mask: None,
                    }
                } else {
                    node
                });
            }
        }
        Ok(nodes)
    }
}
#[derive(Clone, Default)]
pub struct Recording {
    intrinsic: Option<[u32; 2]>,
    origin: [f32; 2],
    color: [u8; 4],
    passes: Vec<Pass>,
    nodes: usize,
    commands: usize,
}
fn remap(nodes: &mut [VectorNode], matrix: Affine2) -> Result<()> {
    for node in nodes {
        let transform = match node {
            VectorNode::Path { transform, .. }
            | VectorNode::Bitmap { transform, .. }
            | VectorNode::Group { transform, .. } => transform,
        };
        *transform = append_affine(*transform, matrix)?;
    }
    Ok(())
}

impl Recording {
    /// Bounds declared by an imported metafile. A live recording instead
    /// takes its replay dimensions from the target surface.
    pub fn intrinsic_size(&self) -> Option<[u32; 2]> {
        self.intrinsic
    }
    /// Image constructors and embedded images use a local origin. A layer
    /// replay preserves the original device coordinates instead.
    pub fn as_image(&self) -> Result<(ImageInput, [u32; 2])> {
        let size = self
            .intrinsic
            .context("recording has no intrinsic bounds")?;
        let [x, y] = self.origin;
        Ok((self.replay(size, [1., 0., 0., 1., -x, -y])?, size))
    }
    pub fn clear(&mut self, color: [u8; 4]) {
        *self = Self {
            color,
            ..Default::default()
        };
    }
    /// Append only on successful validation. Sources are immutable leases,
    /// never references to another layer or live GPU objects.
    pub fn append(
        &mut self,
        mut nodes: Vec<VectorNode>,
        source: Option<(ImageInput, [u32; 2])>,
        view: Affine2,
    ) -> Result<()> {
        if nodes.is_empty() {
            return Ok(());
        }
        let mut bitmaps = BTreeMap::new();
        if let Some((_, size)) = &source {
            bitmaps.insert(0, *size);
        }
        remap(
            &mut nodes,
            invert_affine(view).context("singular recording view")?,
        )?;
        let cost = validate_nodes(&nodes, &bitmaps).map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(
            self.nodes + cost.nodes <= MAX_NODES
                && self.commands + cost.path_commands <= MAX_COMMANDS,
            "vector recording limit"
        );
        if source.is_none()
            && let Some(last) = self.passes.last_mut().filter(|p| p.source.is_none())
        {
            last.nodes.extend(nodes);
        } else {
            ensure!(
                self.passes.len() < IMAGE_GRAPH_MAX_DEPTH / 2 - 1,
                "recording texture pass limit"
            );
            self.passes.push(Pass {
                copies: BTreeSet::new(),
                raster: BTreeMap::new(),
                clips: BTreeMap::new(),
                nodes,
                source: source.map(|(i, _)| i),
            });
        }
        self.nodes += cost.nodes;
        self.commands += cost.path_commands;
        Ok(())
    }
    pub fn replay(&self, size: [u32; 2], view: Affine2) -> Result<ImageInput> {
        crate::rgba_len(size[0], size[1])?;
        let mut result = ImageInput::Solid {
            size,
            color: self.color,
        };
        for pass in &self.passes {
            let mut nodes = pass.replay_nodes()?;
            remap(&mut nodes, view)?;
            let effect = if let Some(texture) = &pass.source {
                result = ImageInput::Raster {
                    destination: Box::new(result),
                    source: Box::new(texture.clone()),
                };
                ImageEffect::VectorScenePair { nodes }
            } else {
                ImageEffect::VectorScene { nodes }
            };
            result = ImageInput::Process {
                input: Box::new(result),
                effects: Arc::from(serde_json::to_vec(&[effect])?),
            };
        }
        Ok(result)
    }

    /// Legacy PNG preview export for self-contained geometry. External images must never be
    /// serialized as storage paths or executable image-processing graphs.
    pub fn attach(&self, mut png: Vec<u8>) -> Result<Vec<u8>> {
        ensure!(
            png.starts_with(b"\x89PNG\r\n\x1a\n") && png.len() >= 45,
            "expected PNG preview"
        );
        if self.passes.iter().any(|p| {
            p.source.is_some()
                || !p.raster.is_empty()
                || !p.clips.is_empty()
                || !p.copies.is_empty()
        }) {
            return Ok(png);
        }
        let nodes = self.passes.first().map_or(&[][..], |p| p.nodes.as_slice());
        let data = serde_json::to_vec(&(1u8, self.color, nodes))?;
        ensure!(
            data.len() + png.len() <= MAX_BYTES,
            "vector record byte budget"
        );
        let mut hash = crc32fast::Hasher::new();
        hash.update(CHUNK);
        hash.update(&data);
        let mut chunk = Vec::with_capacity(data.len() + 12);
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(CHUNK);
        chunk.extend(data);
        chunk.extend_from_slice(&hash.finalize().to_be_bytes());
        // Immediately after IHDR. Ordinary PNG readers ignore this chunk.
        png.splice(33..33, chunk);
        Ok(png)
    }

    pub fn load(bytes: Vec<u8>) -> Result<Self> {
        Self::load_with_layout(bytes, &|_| {
            anyhow::bail!("metafile requires a scoped font library")
        })
    }
    pub fn load_with_layout(bytes: Vec<u8>, layout: &MetafileLayout<'_>) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "vector record byte budget");
        if bytes.get(40..44) == Some(b" EMF".as_slice()) {
            return emf::decode_with_layout(&bytes, layout);
        }
        let intrinsic = crate::encoded_dimensions_hint(&bytes);
        let mut record = Self::default();
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(37..41) == Some(CHUNK.as_slice()) {
            let len = u32::from_be_bytes(bytes[33..37].try_into()?) as usize;
            ensure!(
                len <= MAX_BYTES && len + 45 <= bytes.len(),
                "truncated vector record"
            );
            let end = 41 + len;
            ensure!(
                crc32fast::hash(&bytes[37..end])
                    == u32::from_be_bytes(bytes[end..end + 4].try_into()?),
                "bad vector record CRC"
            );
            let (version, color, nodes): (u8, [u8; 4], Vec<VectorNode>) =
                serde_json::from_slice(&bytes[41..end])?;
            ensure!(version == 1, "unknown vector recording version");
            record.clear(color);
            record.append(nodes, None, IDENTITY)?;
        } else {
            let size = crate::encoded_dimensions_hint(&bytes).context("unknown record image")?;
            crate::rgba_len(size[0], size[1])?;
            let input = ImageInput::Encoded {
                name: "record".into(),
                bytes: bytes.into(),
                size,
            };
            record.append(
                vec![VectorNode::Bitmap {
                    id: 0,
                    transform: IDENTITY,
                    smoothing: true,
                    opacity: 1.,
                }],
                Some((input, size)),
                IDENTITY,
            )?;
        }
        record.intrinsic = intrinsic;
        Ok(record)
    }
}
