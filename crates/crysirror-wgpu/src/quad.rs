// SPDX-License-Identifier: MPL-2.0
//! Fixed-function 2D pipelines. Each set belongs to one device, target
//! format and pair of layouts. Subtree renderers share their parent's set.
use super::{
    Blend, LAYER_ATTR, Renderer, blend_slot, clip_sampling, layer_blend, premultiplied_blend,
};
use crysirror_tasks::profile::Profiler;
use std::sync::OnceLock;

const BLENDS: [Blend; 16] = [
    Blend::Normal,
    Blend::Add,
    Blend::Subtract,
    Blend::Multiply,
    Blend::Screen,
    Blend::Atop,
    Blend::AtopMultiply,
    Blend::AtopScreen,
    Blend::AtopCopy,
    Blend::SourceOver,
    Blend::Modulate,
    Blend::InverseDestination,
    Blend::ModulateAdd,
    Blend::DestinationIn,
    Blend::DestinationOut,
    Blend::Opaque,
];

type Slot = OnceLock<wgpu::RenderPipeline>;

pub(super) struct Quads {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    pub(super) shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    filtered_layout: wgpu::PipelineLayout,
    plain: [Slot; BLENDS.len()],
    filtered: [Slot; BLENDS.len()],
    rgba_add: Slot,
    rgba_subtract: Slot,
    stored: Slot,
    timings: Profiler,
}

impl Quads {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        shader: wgpu::ShaderModule,
        layout: wgpu::PipelineLayout,
        filtered_layout: wgpu::PipelineLayout,
        timings: Profiler,
    ) -> Self {
        let quads = Self {
            device: device.clone(),
            format,
            shader,
            layout,
            filtered_layout,
            plain: Default::default(),
            filtered: Default::default(),
            rgba_add: Slot::new(),
            rgba_subtract: Slot::new(),
            stored: Slot::new(),
            timings,
        };
        quads.get(Blend::Normal, false, false);
        quads
    }

    pub(super) fn get(
        &self,
        blend: Blend,
        filtered: bool,
        rgba_contribution: bool,
    ) -> &wgpu::RenderPipeline {
        // Component mattes accumulate alpha even when subtracting colour.
        // Stored-byte modes vary through filter records, not pipeline state.
        let (slot, blend, filtered) = if rgba_contribution {
            if blend == Blend::Subtract {
                (&self.rgba_subtract, Blend::Subtract, true)
            } else {
                (&self.rgba_add, Blend::Add, true)
            }
        } else if matches!(blend, Blend::StoredByte { .. }) {
            (&self.stored, blend, true)
        } else {
            let slots = if filtered {
                &self.filtered
            } else {
                &self.plain
            };
            (&slots[blend_slot(blend)], blend, filtered)
        };
        slot.get_or_init(|| {
            let _span = self.timings.span(
                0,
                if blend == Blend::Normal && !filtered {
                    "quad.prewarm"
                } else {
                    "quad.first_use"
                },
            );
            self.create(blend, filtered, rgba_contribution)
        })
    }

    fn create(
        &self,
        blend: Blend,
        filtered: bool,
        rgba_contribution: bool,
    ) -> wgpu::RenderPipeline {
        let (color, alpha) = if rgba_contribution {
            let add = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            let color = if blend == Blend::Subtract {
                wgpu::BlendComponent {
                    operation: wgpu::BlendOperation::ReverseSubtract,
                    ..add
                }
            } else {
                add
            };
            (color, add)
        } else {
            layer_blend(blend)
        };
        let entry = if matches!(blend, Blend::StoredByte { .. }) {
            "fs_stored"
        } else {
            match (filtered, premultiplied_blend(blend)) {
                (false, true) => "fs_premultiply",
                (false, false) => "fs_main",
                (true, true) => "fs_filtered_premultiply",
                (true, false) => "fs_filtered",
            }
        };
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("layer compositing"),
                layout: Some(if filtered {
                    &self.filtered_layout
                } else {
                    &self.layout
                }),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<clip_sampling::LayerVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &LAYER_ATTR,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.format,
                        blend: Some(wgpu::BlendState { color, alpha }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
            })
    }
}

impl Renderer {
    /// Exercise every fixed quad and puppet variant for offline console shader collection
    /// or validation. Normal players only need the variants they actually draw.
    pub fn prewarm_layer_pipelines(&self) {
        self.draw_pipelines.puppet.prewarm();
        let quads = &self.draw_pipelines.quads;
        for filtered in [false, true] {
            for blend in BLENDS {
                quads.get(blend, filtered, false);
            }
        }
        quads.get(Blend::Add, true, true);
        quads.get(Blend::Subtract, true, true);
        quads.get(
            Blend::StoredByte {
                mode: crysirror_image::rgb_lut::ConstantByteBlend::Normal,
                force_source_opaque: false,
                force_output_opaque: false,
            },
            true,
            false,
        );
    }
}
