// SPDX-License-Identifier: MPL-2.0
//! Compose intersections of union masks with ordinary offscreen mesh passes.
use super::{FramePart, MAX_LAYER_DEPTH, MAX_PARTS, MAX_VERTICES, PartBlend, PuppetFrame};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

impl PuppetFrame {
    /// Each scope unions its writers. Successive scopes intersect the result,
    /// inverting only the scopes marked outside. Apply after canvas mapping.
    pub fn with_mask_stacks(mut self, stacks: Vec<Vec<(bool, Vec<usize>)>>) -> Result<Self> {
        ensure!(
            self.layers.is_empty() && self.parts.len() == stacks.len(),
            "invalid mask stack input"
        );
        self.validate()?;
        let mut references = 0usize;
        let mut vertices = 0usize;
        let mut layers = 0usize;
        let mut writers = BTreeMap::new();
        // Keep raw generators independent of their own display masks. A
        // visible writer can itself become a layer composite further below.
        for (i, stack) in stacks.iter().enumerate() {
            ensure!(stack.len() <= MAX_LAYER_DEPTH + 1, "mask depth");
            layers += stack.len().saturating_sub(1);
            for (_, ids) in stack {
                ensure!(!ids.is_empty(), "empty mask scope");
                references += ids.len();
                for &id in ids {
                    ensure!(id != i, "self mask");
                    let source = self.parts.get(id).context("mask index")?;
                    vertices += source.positions.len();
                    ensure!(
                        vertices <= MAX_VERTICES && references <= MAX_PARTS * 4,
                        "mask geometry budget"
                    );
                    if stacks[id].len() > 1 && !writers.contains_key(&id) {
                        let mut writer = source.clone();
                        writer.visible = false;
                        writer.masks.clear();
                        writer.invert_mask = false;
                        writers.insert(id, (0usize, writer));
                    }
                }
            }
        }
        ensure!(
            layers <= 128 && layers.saturating_mul(self.textures.len()) <= 65536,
            "mask pass budget"
        );
        for (index, writer) in writers.values_mut() {
            *index = self.parts.len();
            self.parts.push(writer.clone());
        }
        for (i, mut stack) in stacks.into_iter().enumerate() {
            if stack.is_empty() {
                continue;
            }
            for (_, ids) in &mut stack {
                for id in ids {
                    if let Some((replacement, _)) = writers.get(id) {
                        *id = *replacement;
                    }
                }
            }
            let (outside, ids) = stack.pop().unwrap();
            if !stack.is_empty() {
                let original = &self.parts[i];
                let mut draw = original.clone();
                let blend = draw.blend;
                draw.blend = PartBlend::Normal;
                let mut child = None;
                for (invert, indices) in stack {
                    let mut parts = Vec::with_capacity(indices.len() + 1);
                    for index in indices {
                        let mut writer = self.parts[index].clone();
                        writer.visible = false;
                        writer.masks.clear();
                        writer.invert_mask = false;
                        parts.push(writer);
                    }
                    draw.masks = (0..parts.len()).collect();
                    draw.invert_mask = invert;
                    parts.push(draw);
                    child = Some(PuppetFrame {
                        size: self.size,
                        stored_rgb: self.stored_rgb,
                        coverage_masks: self.coverage_masks,
                        parts,
                        textures: self.textures.clone(),
                        layers: child.into_iter().collect(),
                    });
                    let [w, h] = self.size;
                    draw = FramePart {
                        id: original.id.clone(),
                        texture: self.textures.len() as u32,
                        positions: vec![[0., 0.], [w, 0.], [0., h], [w, h]],
                        indices: vec![0, 1, 2, 2, 1, 3],
                        uvs: vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
                        colors: vec![[1.; 4]; 4],
                        screen: vec![],
                        visible: original.visible,
                        blend: PartBlend::Normal,
                        masks: vec![],
                        alpha_transfer: None,
                        invert_mask: false,
                    };
                }
                draw.texture += self.layers.len() as u32;
                draw.blend = blend;
                self.layers.push(child.unwrap());
                self.parts[i] = draw;
            }
            self.parts[i].masks = ids;
            self.parts[i].invert_mask = outside;
        }
        self.validate()?;
        Ok(self)
    }
    /// Resource bindings and mask policy belong to the whole draw tree.
    pub fn bind_layers(&mut self, textures: &[String], coverage: bool) {
        self.textures.clear();
        self.textures.extend_from_slice(textures);
        self.coverage_masks = coverage;
        for child in &mut self.layers {
            child.bind_layers(textures, coverage)
        }
    }
}
