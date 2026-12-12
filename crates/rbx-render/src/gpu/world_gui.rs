//! The world-space GUI pass: offscreen canvas textures and 3D quads.
//!
//! A layer's 2D draw list is rendered into its own `Rgba8Unorm` texture by
//! [`OverlayPass`], then composited as a camera-facing or face-aligned quad
//! after the display transform. Non-`AlwaysOnTop` quads depth-test against the
//! scene's depth buffer; `AlwaysOnTop` quads skip the test. The observable
//! contract is `docs/spec/world-gui.md`.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::text::GlyphCache;

use super::GpuError;
use super::overlay::{OverlayFrame, OverlayPass, OverlayTextures};
use super::pipelines::FINAL_FORMAT;
use super::shaders::{self, BindingKind, BindingSpec, ShaderDef};

/// One layer's prepared overlay content, supplied only when it changed.
#[derive(Debug, Clone, Copy)]
pub struct WorldGuiContent<'a> {
    /// The prepared canvas draw list at its logical size.
    pub frame: &'a OverlayFrame,
}

/// One world-space GUI quad.
#[derive(Debug, Clone, Copy)]
pub struct WorldGuiItem<'a> {
    /// Layer identity, used as the texture cache key.
    pub key: u64,
    /// Physical canvas texture size in pixels.
    pub canvas_size: [u32; 2],
    /// World-space corners in top-left, top-right, bottom-right and
    /// bottom-left order.
    pub corners: [[f32; 3]; 4],
    /// Whether the quad ignores scene depth.
    pub always_on_top: bool,
    /// Canvas colour multiplier.
    pub brightness: f32,
    /// Blend towards `light`.
    pub light_influence: f32,
    /// Display-space world light factor.
    pub light: [f32; 3],
    /// Camera distance in studs.
    pub distance: f32,
    /// Maximum camera distance; non-positive means no limit.
    pub max_distance: f32,
    /// Re-render the canvas texture when set; `None` reuses the cached one.
    pub content: Option<WorldGuiContent<'a>>,
}

/// One frame's world-space GUI work.
#[derive(Debug, Clone)]
pub struct WorldGuiSubmission<'a> {
    /// The quads, in layer order.
    pub items: Vec<WorldGuiItem<'a>>,
    /// The glyph cache whose atlas the canvases were prepared from.
    pub glyphs: &'a GlyphCache,
}

const WORLD_GUI_BINDINGS: &[BindingSpec] = &[
    BindingSpec {
        group: 0,
        binding: 0,
        kind: BindingKind::Uniform,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
    },
    BindingSpec {
        group: 1,
        binding: 0,
        kind: BindingKind::DepthTexture,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
    BindingSpec {
        group: 2,
        binding: 0,
        kind: BindingKind::Texture,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
    BindingSpec {
        group: 2,
        binding: 1,
        kind: BindingKind::FilteringSampler,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
];

const WORLD_GUI_SHADER: ShaderDef = ShaderDef {
    name: "world_gui",
    body: include_str!("../../shaders/world_gui.wgsl"),
    bindings: WORLD_GUI_BINDINGS,
};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct WorldGuiUniforms {
    view_proj: [[f32; 4]; 4],
    target_size: [f32; 2],
    depth_epsilon: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct WorldGuiVertex {
    position: [f32; 3],
    uv: [f32; 2],
    tint: [f32; 4],
    params: [f32; 2],
}

const UNIT_UV: [[f32; 2]; 6] = [
    [0.0, 0.0],
    [1.0, 0.0],
    [1.0, 1.0],
    [0.0, 0.0],
    [1.0, 1.0],
    [0.0, 1.0],
];

/// One cached canvas texture.
#[derive(Debug)]
struct CachedCanvas {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: [u32; 2],
}

/// The world-space GUI renderer state.
#[derive(Debug)]
pub(crate) struct WorldGuiPass {
    layouts: [wgpu::BindGroupLayout; 3],
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    canvases: HashMap<u64, CachedCanvas>,
}

impl WorldGuiPass {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let layouts = {
            let layouts = shaders::create_bind_group_layouts(device, &WORLD_GUI_SHADER);
            let mut iter = layouts.into_iter();
            [
                iter.next().expect("world GUI shader declares group 0"),
                iter.next().expect("world GUI shader declares group 1"),
                iter.next().expect("world GUI shader declares group 2"),
            ]
        };
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rbx-render world gui"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2])],
            immediate_size: 0,
        });
        let shader = shaders::create_module(device, &WORLD_GUI_SHADER);
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<WorldGuiVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 12,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 20,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 36,
                    shader_location: 3,
                },
            ],
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rbx-render world gui"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FINAL_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render world gui sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        Self {
            layouts,
            pipeline,
            sampler,
            canvases: HashMap::new(),
        }
    }

    /// Renders changed canvases into their cached textures.
    pub(crate) fn prepare_canvases(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        overlay: &mut OverlayPass,
        submission: &WorldGuiSubmission<'_>,
    ) -> Result<(), GpuError> {
        if submission.items.iter().any(|item| item.content.is_some()) {
            overlay
                .try_set_glyph_atlas(submission.glyphs.atlas())
                .map_err(GpuError::from)?;
        }
        let mut live = Vec::with_capacity(submission.items.len());
        for item in &submission.items {
            live.push(item.key);
            let Some(content) = item.content else {
                continue;
            };
            let width = item.canvas_size[0].clamp(1, 8192);
            let height = item.canvas_size[1].clamp(1, 8192);
            let size = [width, height];
            let needs_texture = self
                .canvases
                .get(&item.key)
                .is_none_or(|canvas| canvas.size != size);
            if needs_texture {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("rbx-render world gui canvas"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("rbx-render world gui canvas"),
                    layout: &self.layouts[2],
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });
                self.canvases.insert(
                    item.key,
                    CachedCanvas {
                        _texture: texture,
                        view,
                        bind_group,
                        size,
                    },
                );
            }
            let Some(canvas) = self.canvases.get(&item.key) else {
                continue;
            };
            // The overlay pass reuses one instance buffer and uniform buffer
            // for every target. Two overlay encodes in one command buffer
            // would share the last upload's data, so each canvas is submitted
            // on its own before the frame's main command buffer.
            let mut canvas_encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rbx-render world gui canvas"),
                });
            canvas_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rbx-render world gui clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &canvas.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            overlay
                .encode(
                    &mut canvas_encoder,
                    &canvas.view,
                    wgpu::TextureFormat::Rgba8Unorm,
                    (width, height),
                    content.frame,
                    &OverlayTextures::new(),
                )
                .map_err(GpuError::from)?;
            queue.submit(std::iter::once(canvas_encoder.finish()));
        }
        let live: std::collections::HashSet<u64> = live.into_iter().collect();
        self.canvases.retain(|key, _| live.contains(key));
        Ok(())
    }

    /// Encodes the composited quads into the display target.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
        view_proj: [[f32; 4]; 4],
        submission: &WorldGuiSubmission<'_>,
    ) {
        let mut order: Vec<&WorldGuiItem<'_>> = submission
            .items
            .iter()
            .filter(|item| {
                !(item.max_distance > 0.0 && item.distance > item.max_distance)
                    && self.canvases.contains_key(&item.key)
            })
            .collect();
        if order.is_empty() {
            return;
        }
        order.sort_by(|left, right| {
            left.always_on_top
                .cmp(&right.always_on_top)
                .then_with(|| right.distance.total_cmp(&left.distance))
                .then_with(|| left.key.cmp(&right.key))
        });
        let mut vertices = Vec::with_capacity(order.len() * 6);
        for item in &order {
            let light = item.light;
            let influence = item.light_influence.clamp(0.0, 1.0);
            let brightness = if item.brightness.is_finite() {
                item.brightness.max(0.0)
            } else {
                1.0
            };
            let tint = [
                (1.0 + (light[0] - 1.0) * influence) * brightness,
                (1.0 + (light[1] - 1.0) * influence) * brightness,
                (1.0 + (light[2] - 1.0) * influence) * brightness,
                1.0,
            ];
            let params = [if item.always_on_top { 0.0 } else { 1.0 }, 0.0];
            for (index, uv) in UNIT_UV.iter().enumerate() {
                let corner = item.corners[[0, 1, 2, 0, 2, 3][index]];
                vertices.push(WorldGuiVertex {
                    position: corner,
                    uv: *uv,
                    tint,
                    params,
                });
            }
        }
        let uniform = WorldGuiUniforms {
            view_proj,
            target_size: [width as f32, height as f32],
            depth_epsilon: 2.0e-4,
            _pad: 0.0,
        };
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rbx-render world gui uniforms"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render world gui uniforms"),
            layout: &self.layouts[0],
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        let depth_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render world gui depth"),
            layout: &self.layouts[1],
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rbx-render world gui vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render world gui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &frame_bind_group, &[]);
        pass.set_bind_group(1, &depth_bind_group, &[]);
        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        for (draw, item) in order.iter().enumerate() {
            let Some(canvas) = self.canvases.get(&item.key) else {
                continue;
            };
            pass.set_bind_group(2, &canvas.bind_group, &[]);
            pass.draw(draw as u32 * 6..draw as u32 * 6 + 6, 0..1);
        }
    }
}
