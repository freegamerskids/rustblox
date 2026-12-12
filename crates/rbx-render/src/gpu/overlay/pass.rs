//! The wgpu pipeline that composites a prepared overlay frame.
//!
//! The pass is encoded after the 3D post chain, with `LoadOp::Load` on the
//! display target. [`OverlayPass::set_glyph_atlas`] uploads the atlas whose
//! generation changed while [`super::OverlayFrame::prepare`] rasterised new
//! glyphs; [`OverlayPass::encode`] then uploads the frame buffers and draws
//! the batches in paint order.

use std::collections::HashMap;

use bytemuck::bytes_of;
use wgpu::util::DeviceExt;

use crate::text::GlyphAtlas;

use super::OverlayError;
use super::draw_list::ImageHandle;
use super::geometry::{OverlayFrame, OverlayInstance, OverlayTextures, TextureKey};

use super::super::shaders;
use super::super::shaders::{BindingKind, BindingSpec, ShaderDef};

const OVERLAY_BINDINGS: &[BindingSpec] = &[
    BindingSpec {
        group: 0,
        binding: 0,
        kind: BindingKind::Uniform,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
    },
    BindingSpec {
        group: 0,
        binding: 1,
        kind: BindingKind::StorageRead,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
    BindingSpec {
        group: 0,
        binding: 2,
        kind: BindingKind::StorageRead,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
    BindingSpec {
        group: 1,
        binding: 0,
        kind: BindingKind::Texture,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
    BindingSpec {
        group: 1,
        binding: 1,
        kind: BindingKind::FilteringSampler,
        visibility: wgpu::ShaderStages::FRAGMENT,
    },
];

/// The overlay WGSL module and its resource interface.
pub(crate) const OVERLAY_SHADER: ShaderDef = ShaderDef {
    name: "overlay",
    body: include_str!("../../../shaders/overlay.wgsl"),
    bindings: OVERLAY_BINDINGS,
};

/// The per-frame constants.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct OverlayUniforms {
    target_size: [f32; 2],
    decode_srgb: f32,
    _pad: f32,
}

const UNIT_VERTICES: [[f32; 2]; 6] = [
    [0.0, 0.0],
    [1.0, 0.0],
    [1.0, 1.0],
    [0.0, 0.0],
    [1.0, 1.0],
    [0.0, 1.0],
];

const MIN_BUFFER_BYTES: u64 = 16;

/// An uploaded glyph atlas bound for sampling.
#[derive(Debug)]
struct AtlasTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    size: [u32; 2],
    generation: Option<u64>,
}

/// An uploaded image texture bound for sampling.
#[derive(Debug)]
struct OwnedImage {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    nearest_bind_group: wgpu::BindGroup,
    size: [u32; 2],
}

/// The wgpu overlay renderer.
///
/// One pass owns its pipelines for every target format it has seen, a
/// one-pixel white texture for fills, the glyph atlas texture, caller-uploaded
/// image textures and reusable instance, clip and ramp buffers.
#[derive(Debug)]
pub struct OverlayPass {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layouts: [wgpu::BindGroupLayout; 2],
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,
    white_bind_group: wgpu::BindGroup,
    _white_view: wgpu::TextureView,
    unit_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    instance_capacity: u64,
    clip_buffer: wgpu::Buffer,
    clip_capacity: u64,
    stop_buffer: wgpu::Buffer,
    stop_capacity: u64,
    uniform_buffer: wgpu::Buffer,
    scene_bind_group: wgpu::BindGroup,
    atlas: Option<AtlasTexture>,
    images: HashMap<ImageHandle, OwnedImage>,
}

impl OverlayPass {
    /// Creates the pipelines and reusable buffers on an existing device.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let layouts: [wgpu::BindGroupLayout; 2] = {
            let layouts = shaders::create_bind_group_layouts(device, &OVERLAY_SHADER);
            let mut iter = layouts.into_iter();
            [
                iter.next().expect("overlay shader declares group 0"),
                iter.next().expect("overlay shader declares group 1"),
            ]
        };
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rbx-render overlay"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
            immediate_size: 0,
        });
        let shader = shaders::create_module(device, &OVERLAY_SHADER);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render overlay sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render overlay nearest sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let white = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render overlay white"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &white,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white_view = white.create_view(&wgpu::TextureViewDescriptor::default());
        let white_bind_group =
            create_texture_bind_group(device, &layouts[1], &white_view, &sampler);
        let unit_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rbx-render overlay unit quad"),
            contents: bytemuck::cast_slice(&UNIT_VERTICES),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let instance_buffer = create_buffer(
            device,
            "rbx-render overlay instances",
            MIN_BUFFER_BYTES,
            wgpu::BufferUsages::VERTEX,
        );
        let clip_buffer = create_buffer(
            device,
            "rbx-render overlay clips",
            MIN_BUFFER_BYTES,
            wgpu::BufferUsages::STORAGE,
        );
        let stop_buffer = create_buffer(
            device,
            "rbx-render overlay gradient stops",
            MIN_BUFFER_BYTES,
            wgpu::BufferUsages::STORAGE,
        );
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rbx-render overlay uniforms"),
            contents: bytes_of(&OverlayUniforms {
                target_size: [1.0, 1.0],
                decode_srgb: 0.0,
                _pad: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let scene_bind_group = create_scene_bind_group(
            device,
            &layouts[0],
            &uniform_buffer,
            &clip_buffer,
            &stop_buffer,
        );
        Self {
            device: device.clone(),
            queue: queue.clone(),
            layouts,
            pipeline_layout,
            shader,
            pipelines: HashMap::new(),
            sampler,
            nearest_sampler,
            white_bind_group,
            _white_view: white_view,
            unit_buffer,
            instance_buffer,
            instance_capacity: MIN_BUFFER_BYTES,
            clip_buffer,
            clip_capacity: MIN_BUFFER_BYTES,
            stop_buffer,
            stop_capacity: MIN_BUFFER_BYTES,
            uniform_buffer,
            scene_bind_group,
            atlas: None,
            images: HashMap::new(),
        }
    }

    /// Uploads `atlas` when its generation changed since the last upload.
    ///
    /// This is the infallible compatibility form; an atlas larger than the
    /// device limit is ignored. Use [`OverlayPass::try_set_glyph_atlas`] to
    /// observe that failure.
    pub fn set_glyph_atlas(&mut self, atlas: &GlyphAtlas) {
        let _ = self.try_set_glyph_atlas(atlas);
    }

    /// Uploads `atlas` when its generation changed since the last upload.
    ///
    /// Preparing an overlay frame can pack new glyphs, so callers prepare
    /// first and then call this before [`OverlayPass::encode`]. A same-size
    /// atlas is rewritten in place; a resized one replaces the texture and its
    /// bind group. Fails with [`OverlayError::TextureTooLarge`] when the atlas
    /// exceeds the device's texture limit.
    pub fn try_set_glyph_atlas(&mut self, atlas: &GlyphAtlas) -> Result<(), OverlayError> {
        let max = self.device.limits().max_texture_dimension_2d;
        if atlas.width() > max || atlas.height() > max {
            return Err(OverlayError::TextureTooLarge {
                width: atlas.width(),
                height: atlas.height(),
            });
        }
        let generation = atlas.generation();
        let size = [atlas.width(), atlas.height()];
        if self
            .atlas
            .as_ref()
            .is_some_and(|bound| bound.size == size && bound.generation == Some(generation))
        {
            return Ok(());
        }
        let recreate = self.atlas.as_ref().is_none_or(|bound| bound.size != size);
        if recreate {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("rbx-render overlay glyph atlas"),
                size: wgpu::Extent3d {
                    width: atlas.width(),
                    height: atlas.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group =
                create_texture_bind_group(&self.device, &self.layouts[1], &view, &self.sampler);
            self.atlas = Some(AtlasTexture {
                texture,
                bind_group,
                size,
                generation: None,
            });
        }
        let Some(bound) = self.atlas.as_mut() else {
            return Ok(());
        };
        upload_rows(&self.queue, &bound.texture, atlas.pixels(), size);
        bound.generation = Some(generation);
        Ok(())
    }

    /// Uploads a straight-alpha RGBA8 image for overlay [`ImageHandle`]s.
    ///
    /// The texture is created on first use and rewritten in place while its
    /// size stays the same. Use [`OverlayPass::remove_image`] when the handle
    /// is retired so its GPU memory is released.
    pub fn upload_image(
        &mut self,
        handle: ImageHandle,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), OverlayError> {
        let Some(expected) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
        else {
            return Err(OverlayError::InvalidTextureSize { texture: handle });
        };
        if width == 0 || height == 0 {
            return Err(OverlayError::InvalidTextureSize { texture: handle });
        }
        let max = self.device.limits().max_texture_dimension_2d;
        if width > max || height > max {
            return Err(OverlayError::TextureTooLarge { width, height });
        }
        if rgba.len() != expected {
            return Err(OverlayError::ImageDataSize {
                texture: handle,
                expected,
                actual: rgba.len(),
            });
        }
        let size = [width, height];
        let recreate = self
            .images
            .get(&handle)
            .is_none_or(|image| image.size != size);
        if recreate {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("rbx-render overlay image"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group =
                create_texture_bind_group(&self.device, &self.layouts[1], &view, &self.sampler);
            let nearest_bind_group = create_texture_bind_group(
                &self.device,
                &self.layouts[1],
                &view,
                &self.nearest_sampler,
            );
            self.images.insert(
                handle,
                OwnedImage {
                    texture,
                    bind_group,
                    nearest_bind_group,
                    size,
                },
            );
        }
        let Some(image) = self.images.get(&handle) else {
            return Ok(());
        };
        upload_rows(&self.queue, &image.texture, rgba, size);
        Ok(())
    }

    /// Removes an uploaded image and returns whether it existed.
    pub fn remove_image(&mut self, handle: ImageHandle) -> bool {
        self.images.remove(&handle).is_some()
    }

    /// Removes every uploaded image.
    pub fn clear_images(&mut self) {
        self.images.clear();
    }

    /// The number of uploaded images.
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    /// Encodes the overlay into `target`.
    ///
    /// The target is loaded, not cleared: the pass composites over whatever
    /// the 3D post chain produced. `viewport` is the physical pixel size of
    /// the target.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        target_format: wgpu::TextureFormat,
        viewport: (u32, u32),
        frame: &OverlayFrame,
        textures: &OverlayTextures,
    ) -> Result<(), OverlayError> {
        if viewport.0 == 0 || viewport.1 == 0 {
            return Err(OverlayError::InvalidViewport {
                width: viewport.0 as f32,
                height: viewport.1 as f32,
            });
        }
        if target_format.is_depth_stencil_format()
            || target_format.is_compressed()
            || target_format.is_multi_planar_format()
            || !matches!(
                target_format,
                wgpu::TextureFormat::Rgba8Unorm
                    | wgpu::TextureFormat::Rgba8UnormSrgb
                    | wgpu::TextureFormat::Bgra8Unorm
                    | wgpu::TextureFormat::Bgra8UnormSrgb
                    | wgpu::TextureFormat::Rgba16Float
                    | wgpu::TextureFormat::Rgba32Float
                    | wgpu::TextureFormat::Rgb10a2Unorm
            )
        {
            return Err(OverlayError::UnsupportedTargetFormat {
                format: format!("{target_format:?}"),
            });
        }
        let geometry = frame.geometry();
        if geometry.instances.is_empty() || geometry.batches.is_empty() {
            return Ok(());
        }
        if geometry
            .batches
            .iter()
            .any(|batch| batch.texture == TextureKey::Atlas)
            && self.atlas.is_none()
        {
            return Err(OverlayError::MissingGlyphAtlas);
        }
        for batch in &geometry.batches {
            if let TextureKey::Image { handle, .. } = batch.texture
                && !self.images.contains_key(&handle)
                && textures.get(handle).is_none()
            {
                return Err(OverlayError::MissingImage { texture: handle });
            }
        }
        self.upload(frame, viewport, target_format);
        let pipeline = match self.pipelines.get(&target_format) {
            Some(pipeline) => pipeline.clone(),
            None => {
                let pipeline = self.create_pipeline(target_format);
                self.pipelines.insert(target_format, pipeline.clone());
                pipeline
            }
        };
        let mut image_bind_groups: Vec<(ImageHandle, bool, wgpu::BindGroup)> = Vec::new();
        for batch in &geometry.batches {
            if batch.scissor[2] == 0 || batch.scissor[3] == 0 {
                continue;
            }
            if let TextureKey::Image { handle, pixelated } = batch.texture
                && !self.images.contains_key(&handle)
                && !image_bind_groups
                    .iter()
                    .any(|(key, nearest, _)| *key == handle && *nearest == pixelated)
            {
                let view = textures
                    .get(handle)
                    .ok_or(OverlayError::MissingImage { texture: handle })?;
                let sampler = if pixelated {
                    &self.nearest_sampler
                } else {
                    &self.sampler
                };
                let group =
                    create_texture_bind_group(&self.device, &self.layouts[1], view, sampler);
                image_bind_groups.push((handle, pixelated, group));
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render overlay"),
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
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &self.scene_bind_group, &[]);
        pass.set_vertex_buffer(0, self.unit_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        for batch in &geometry.batches {
            if batch.scissor[2] == 0 || batch.scissor[3] == 0 {
                continue;
            }
            let bind_group = match batch.texture {
                TextureKey::White => &self.white_bind_group,
                TextureKey::Atlas => {
                    let Some(atlas) = self.atlas.as_ref() else {
                        continue;
                    };
                    &atlas.bind_group
                }
                TextureKey::Image { handle, pixelated } => {
                    if let Some(image) = self.images.get(&handle) {
                        if pixelated {
                            &image.nearest_bind_group
                        } else {
                            &image.bind_group
                        }
                    } else {
                        let Some((_, _, group)) = image_bind_groups
                            .iter()
                            .find(|(key, nearest, _)| *key == handle && *nearest == pixelated)
                        else {
                            continue;
                        };
                        group
                    }
                }
            };
            pass.set_bind_group(1, bind_group, &[]);
            pass.set_scissor_rect(
                batch.scissor[0],
                batch.scissor[1],
                batch.scissor[2],
                batch.scissor[3],
            );
            pass.draw(0..6, batch.start..batch.end);
        }
        Ok(())
    }

    fn upload(&mut self, frame: &OverlayFrame, viewport: (u32, u32), format: wgpu::TextureFormat) {
        let geometry = frame.geometry();
        let instances: &[OverlayInstance] = &geometry.instances;
        let mut rebuild = false;
        let needed = (instances.len() as u64) * OverlayInstance::STRIDE;
        if needed > self.instance_capacity {
            self.instance_capacity = next_capacity(needed);
            self.instance_buffer = create_buffer(
                &self.device,
                "rbx-render overlay instances",
                self.instance_capacity,
                wgpu::BufferUsages::VERTEX,
            );
        }
        self.queue
            .write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));
        let clip_bytes = (geometry.clips.len() * std::mem::size_of::<[f32; 4]>()) as u64;
        if clip_bytes > self.clip_capacity {
            self.clip_capacity = next_capacity(clip_bytes);
            self.clip_buffer = create_buffer(
                &self.device,
                "rbx-render overlay clips",
                self.clip_capacity,
                wgpu::BufferUsages::STORAGE,
            );
            rebuild = true;
        }
        if !geometry.clips.is_empty() {
            self.queue
                .write_buffer(&self.clip_buffer, 0, bytemuck::cast_slice(&geometry.clips));
        }
        let stop_bytes = (geometry.stops.len() * std::mem::size_of::<[f32; 4]>()) as u64;
        if stop_bytes > self.stop_capacity {
            self.stop_capacity = next_capacity(stop_bytes);
            self.stop_buffer = create_buffer(
                &self.device,
                "rbx-render overlay gradient stops",
                self.stop_capacity,
                wgpu::BufferUsages::STORAGE,
            );
            rebuild = true;
        }
        if !geometry.stops.is_empty() {
            self.queue
                .write_buffer(&self.stop_buffer, 0, bytemuck::cast_slice(&geometry.stops));
        }
        if rebuild {
            self.scene_bind_group = create_scene_bind_group(
                &self.device,
                &self.layouts[0],
                &self.uniform_buffer,
                &self.clip_buffer,
                &self.stop_buffer,
            );
        }
        let uniforms = OverlayUniforms {
            target_size: [viewport.0 as f32, viewport.1 as f32],
            decode_srgb: if format.has_srgb_suffix() { 1.0 } else { 0.0 },
            _pad: 0.0,
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytes_of(&uniforms));
    }

    fn create_pipeline(&self, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let unit_attributes = [wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        }];
        let unit_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 2]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &unit_attributes,
        };
        let instance_attributes: Vec<wgpu::VertexAttribute> = OverlayInstance::LAYOUT
            .iter()
            .map(|(location, format, offset)| wgpu::VertexAttribute {
                format: *format,
                offset: *offset as u64,
                shader_location: *location,
            })
            .collect();
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: OverlayInstance::STRIDE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &instance_attributes,
        };
        let buffers = [Some(unit_layout), Some(instance_layout)];
        let targets = [Some(wgpu::ColorTargetState {
            format,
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
        })];
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("rbx-render overlay"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
    }
}

fn create_buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(MIN_BUFFER_BYTES),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn next_capacity(needed: u64) -> u64 {
    needed.max(MIN_BUFFER_BYTES).next_power_of_two()
}

fn create_texture_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rbx-render overlay texture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_scene_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    clips: &wgpu::Buffer,
    stops: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rbx-render overlay scene"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: clips.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: stops.as_entire_binding(),
            },
        ],
    })
}

fn upload_rows(queue: &wgpu::Queue, texture: &wgpu::Texture, pixels: &[u8], size: [u32; 2]) {
    let unpadded = (size[0] as usize) * 4;
    let padded = unpadded.div_ceil(256) * 256;
    if padded == unpadded {
        write_rows(queue, texture, pixels, size, unpadded);
        return;
    }
    let mut padded_pixels = vec![0_u8; padded * size[1] as usize];
    for row in 0..size[1] as usize {
        let source = &pixels[row * unpadded..][..unpadded];
        padded_pixels[row * padded..][..unpadded].copy_from_slice(source);
    }
    write_rows(queue, texture, &padded_pixels, size, padded);
}

fn write_rows(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    data: &[u8],
    size: [u32; 2],
    bytes_per_row: usize,
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row as u32),
            rows_per_image: Some(size[1]),
        },
        wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use wgpu::naga;

    use super::{OVERLAY_BINDINGS, OVERLAY_SHADER, OverlayUniforms};
    use crate::gpu::overlay::geometry::OverlayInstance;
    use crate::gpu::shaders::{BindingKind, BindingSpec, source};

    fn structural(kind: BindingKind) -> u32 {
        match kind {
            BindingKind::Uniform => 0,
            BindingKind::StorageRead => 1,
            BindingKind::Texture
            | BindingKind::UnfilterableTexture
            | BindingKind::TextureArray
            | BindingKind::Texture3d
            | BindingKind::CubeTexture => 2,
            BindingKind::DepthTexture | BindingKind::DepthArray => 3,
            BindingKind::FilteringSampler | BindingKind::NonFilteringSampler => 4,
        }
    }

    #[test]
    fn overlay_shader_parses_and_validates() {
        let text = source(&OVERLAY_SHADER);
        let module = naga::front::wgsl::parse_str(&text).expect("overlay.wgsl parses");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|error| panic!("overlay.wgsl does not validate: {error:?}"));
    }

    #[test]
    fn overlay_bindings_match_the_shader_interface() {
        let module =
            naga::front::wgsl::parse_str(&source(&OVERLAY_SHADER)).expect("overlay.wgsl parses");
        let declared: BTreeSet<(u32, u32, u32)> = OVERLAY_BINDINGS
            .iter()
            .map(|binding: &BindingSpec| (binding.group, binding.binding, structural(binding.kind)))
            .collect();
        let mut actual = BTreeSet::new();
        for (_, variable) in module.global_variables.iter() {
            let Some(binding) = variable.binding else {
                continue;
            };
            let ty = &module.types[variable.ty];
            let kind = match variable.space {
                naga::AddressSpace::Uniform => 0,
                naga::AddressSpace::Storage { .. } => 1,
                naga::AddressSpace::Handle => match &ty.inner {
                    naga::TypeInner::Image {
                        class: naga::ImageClass::Depth { .. },
                        ..
                    } => 3,
                    naga::TypeInner::Image { .. } => 2,
                    naga::TypeInner::Sampler { .. } => 4,
                    other => panic!("unsupported overlay binding {other:?}"),
                },
                other => panic!("unsupported overlay address space {other:?}"),
            };
            actual.insert((binding.group, binding.binding, kind));
        }
        assert_eq!(declared, actual);
    }

    #[test]
    fn overlay_uniforms_and_instances_have_fixed_sizes() {
        assert_eq!(std::mem::size_of::<OverlayUniforms>(), 16);
        assert_eq!(OverlayInstance::STRIDE, 240);
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_gradient_rect_and_text_offscreen() {
        use rbx_math::{Color3, ColorSequence, NumberSequence, Vector2};

        use super::OverlayPass;
        use crate::gpu::overlay::draw_list::{
            OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayGradient,
            OverlayGradientKind, OverlayGradientPaint, OverlayRotatedRect, OverlayText,
            OverlayTextRun, OverlayTextStyle, OverlayTileMode,
        };
        use crate::gpu::overlay::{OverlayFrame, OverlayTextures};
        use crate::text::{
            FontFace, FontSizeKey, GlyphAtlas, GlyphCache, GlyphProvider, RasterGlyph, TextError,
        };

        #[derive(Debug)]
        struct BlockGlyphs;

        impl GlyphProvider for BlockGlyphs {
            fn advance_char(&self, _character: char, _face: &FontFace, size: FontSizeKey) -> f32 {
                size.to_px() * 0.5
            }

            fn ascent(&self, _face: &FontFace, size: FontSizeKey) -> f32 {
                size.to_px() * 0.8
            }

            fn rasterize(
                &self,
                _face: &FontFace,
                _size: FontSizeKey,
                character: char,
            ) -> Result<Option<RasterGlyph>, TextError> {
                if character.is_whitespace() {
                    return Ok(None);
                }
                Ok(Some(RasterGlyph {
                    width: 6,
                    height: 8,
                    left: 0,
                    top: -8,
                    advance: 12.0,
                    coverage: vec![255; 48],
                }))
            }
        }

        let _guard = crate::gpu::test_guard();
        let Ok((device, queue)) =
            crate::gpu::open_default_device(&crate::gpu::GpuOptions::default())
        else {
            eprintln!("no GPU adapter available; skipping the ignored overlay test");
            return;
        };
        const WIDTH: u32 = 96;
        const HEIGHT: u32 = 96;
        let paint = OverlayGradientPaint {
            color: ColorSequence::linear(Color3::new(1.0, 0.0, 0.0), Color3::new(0.0, 0.0, 1.0))
                .expect("endpoints are in gamut"),
            transparency: NumberSequence::constant(0.0),
            kind: OverlayGradientKind::Linear,
            rotation: 0.0,
            offset: Vector2::ZERO,
            scale: 1.0,
            tile_mode: OverlayTileMode::Clamp,
        };
        let style = OverlayTextStyle {
            size: Some(24.0),
            color: Some(Color3::new(1.0, 1.0, 1.0)),
            transparency: Some(0.0),
            ..Default::default()
        };
        let list = OverlayDrawList {
            commands: vec![
                OverlayCommand::Gradient(OverlayGradient {
                    rect: OverlayRotatedRect::axis_aligned(rbx_math::Rect::from_corners(
                        8.0, 8.0, 56.0, 56.0,
                    )),
                    corner: OverlayCornerRadii::uniform(8.0),
                    paint,
                    z_index: 0,
                }),
                OverlayCommand::Text(OverlayText {
                    runs: vec![OverlayTextRun {
                        text: "AB".to_owned(),
                        style,
                        position: Vector2::new(60.0, 20.0),
                        width: 24.0,
                    }],
                    gradient: None,
                    stroke: None,
                    rotation: 0.0,
                    pivot: Vector2::ZERO,
                    clip: OverlayRotatedRect::axis_aligned(rbx_math::Rect::from_corners(
                        0.0, 0.0, 100.0, 100.0,
                    )),
                    corner: OverlayCornerRadii::default(),
                    z_index: 1,
                }),
            ],
            clips: Vec::new(),
        };
        let mut glyphs = GlyphCache::new(
            Box::new(BlockGlyphs),
            GlyphAtlas::new(64, 64, 1).expect("atlas is valid"),
        );
        let mut frame = OverlayFrame::new();
        frame
            .prepare(
                &list,
                &mut glyphs,
                Vector2::new(WIDTH as f32, HEIGHT as f32),
            )
            .expect("overlay frame prepares");
        let mut pass = OverlayPass::new(&device, &queue);
        pass.set_glyph_atlas(glyphs.atlas());
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render overlay test target"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rbx-render overlay test"),
        });
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rbx-render overlay test clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        pass.encode(
            &mut encoder,
            &view,
            wgpu::TextureFormat::Rgba8Unorm,
            (WIDTH, HEIGHT),
            &frame,
            &OverlayTextures::new(),
        )
        .expect("overlay encodes");
        queue.submit(Some(encoder.finish()));
        let pixels = read_rgba(&device, &queue, &target, WIDTH, HEIGHT);
        let pixel = |x: u32, y: u32| {
            let index = ((y * WIDTH + x) * 4) as usize;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let left = pixel(14, 32);
        assert!(
            left[0] > left[2] + 40,
            "left gradient side is not red-dominant: {left:?}"
        );
        let right = pixel(50, 32);
        assert!(
            right[2] > right[0] + 40,
            "right gradient side is not blue-dominant: {right:?}"
        );
        let corner = pixel(8, 8);
        assert!(
            u16::from(corner[0]) + u16::from(corner[1]) + u16::from(corner[2]) < 40,
            "rounded corner was not clipped: {corner:?}"
        );
        let inside_corner = pixel(13, 13);
        assert!(
            u16::from(inside_corner[0]) + u16::from(inside_corner[2]) > 100,
            "rounded interior is empty: {inside_corner:?}"
        );
        let first_glyph = pixel(62, 35);
        assert!(
            first_glyph[0] > 200 && first_glyph[1] > 200 && first_glyph[2] > 200,
            "first glyph pixel is not white: {first_glyph:?}"
        );
        let second_glyph = pixel(74, 35);
        assert!(
            second_glyph[0] > 200 && second_glyph[1] > 200 && second_glyph[2] > 200,
            "second glyph pixel is not white: {second_glyph:?}"
        );
    }

    fn read_rgba(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let unpadded = (width as usize) * 4;
        let padded = unpadded.div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render overlay test readback"),
            size: (padded * height as usize) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rbx-render overlay test readback"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded as u32),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll succeeds");
        receiver
            .recv()
            .expect("map callback runs")
            .expect("buffer maps");
        let mapped = slice.get_mapped_range().expect("mapped range is valid");
        let mut pixels = Vec::with_capacity(unpadded * height as usize);
        for row in 0..height as usize {
            let start = row * padded;
            pixels.extend_from_slice(&mapped[start..start + unpadded]);
        }
        drop(mapped);
        buffer.unmap();
        pixels
    }
}
