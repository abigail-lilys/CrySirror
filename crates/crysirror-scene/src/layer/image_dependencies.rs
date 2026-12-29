// Copyright (c) 2026 CrySirror contributors. MPL-2.0.
use super::*;
impl LayerSpec {
    /// Visit retained font aliases, including frozen nested scene inputs.
    pub fn visit_font_dependencies(&self, visitor: &mut dyn FnMut(&str)) {
        match &self.paint {
            Paint::CoverageWrite{paint}=>{let mut layer=self.clone();layer.paint=(**paint).clone();layer.visit_font_dependencies(visitor);},
            Paint::Text { font, .. } => visitor(font),
            Paint::GlyphRun { font, glyphs, .. } => {
                visitor(font);
                for glyph in glyphs {
                    if let Some(font) = &glyph.font {
                        visitor(font);
                    }
                }
            }
            Paint::Snapshot { layers, .. } => {
                for layer in layers.iter() {
                    layer.visit_font_dependencies(visitor);
                }
            }
            _ => {}
        }
    }
    /// Visit immutable image paths without copying glyph/mesh/vertex payloads.
    pub fn visit_image_dependencies(&self, visitor: &mut dyn FnMut(&str)) {
        self.visit_filter_image_dependencies(visitor);
        self.visit_paint_image_dependencies(visitor);
    }
    fn visit_filter_image_dependencies(&self, visitor:&mut dyn FnMut(&str)) {
        if let Some(filter) = &self.filter {
            if let Some(stencil)=&filter.stencil {visitor(&stencil.asset);}
            if let Some(tone) = &filter.tone_curve {
                visitor(&tone.asset);
            }
            if let Some(mask) = &filter.mask {
                visitor(&mask.asset);
            }
            if let Some(program) = &filter.program {
                for image in &program.images {
                    visitor(image);
                }
            }
        }
    }
    fn visit_paint_image_dependencies(&self,visitor:&mut dyn FnMut(&str)) {
        match &self.paint {
            Paint::CoverageWrite{paint}=>{let mut layer=self.clone();layer.paint=(**paint).clone();layer.visit_paint_image_dependencies(visitor);},
            Paint::Image { asset, .. } | Paint::Puppet { asset, .. } => visitor(asset),
            Paint::Snapshot { layers, .. } => {
                for layer in layers.iter() {
                    layer.visit_image_dependencies(visitor);
                }
            }
            Paint::Mesh { frame, .. } => {
                for asset in &frame.textures {
                    visitor(asset);
                }
            }
            Paint::ProjectedMesh { frame, .. } => {
                for part in &frame.parts {
                    if let Some(asset) = &part.texture { visitor(asset); }
                }
            }
            Paint::LegacyMesh { spec } => {
                for asset in spec.textures.iter().flatten() { visitor(asset); }
            }
            Paint::GlyphRun { glyphs, .. } => {
                for glyph in glyphs {
                    if let Some(image) = &glyph.image {
                        visitor(&image.asset);
                    }
                }
            }
            Paint::GlyphView{..}|Paint::CoverageReset{..}|Paint::Group { .. } | Paint::OrderedState { .. } | Paint::Solid { .. } | Paint::Text { .. } | Paint::Backdrop { .. } | Paint::WorldView => (),
        }
    }
}
impl LayerSystem {
    pub fn visit_font_dependencies(&self, visitor: &mut dyn FnMut(ClientId, &str)) {
        for (client, layers) in &self.clients {
            for layer in layers.values() {
                layer.visit_font_dependencies(&mut |font| visitor(ClientId(*client), font));
            }
        }
    }
    /// Enumerate retained dependencies. False is a retirement barrier: an open
    /// transaction may still restore older paths that its journal retains.
    pub fn visit_image_dependencies(&self, visitor: &mut dyn FnMut(ClientId, &str)) -> bool {
        for target in self.targets.allocations.values() {
            if let Some(asset) = &target.spec.initial { visitor(ClientId(target.owner), asset); }
        }
        for (client, layers) in &self.clients {
            for layer in layers.values() {
                if self.targets.allocations.contains_key(&(*client,layer.id)) {
                    layer.visit_filter_image_dependencies(&mut |asset|visitor(ClientId(*client),asset));
                } else {
                    layer.visit_image_dependencies(&mut |asset| visitor(ClientId(*client), asset));
                }
            }
        }
        for (client, transitions) in &self.crossfades {
            for transition in transitions.values() {
                if let Some(rule) = &transition.rule {
                    visitor(ClientId(*client), &rule.asset);
                }
                if let Some(SubtreeTransitionEffect::Dim { rule, .. }) = &transition.effect {
                    visitor(ClientId(*client), &rule.asset);
                }
            }
        }
        for ((client, _), frame) in &self.puppet_frames {
            for asset in &frame.textures {
                visitor(ClientId(*client), asset);
            }
        }
        if let Some(transition) = &self.transition {
            match &transition.spec.effect {
                TransitionEffect::Mask { asset, .. } | TransitionEffect::ByteRule { asset, .. } => visitor(ClientId(transition.owner), asset),
                TransitionEffect::Siglus {
                    mask: Some(asset), ..
                } => visitor(ClientId(transition.owner), asset),
                _ => (),
            }
        }
        self.txn.0.is_empty()
    }
}
