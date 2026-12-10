//! The wgpu renderer: offscreen targets, mesh passes, sun shadows, post
//! effects and the RGBA readback entry point.

use std::sync::Arc;

use bytemuck::bytes_of;
use wgpu::util::DeviceExt;

use crate::scene::{DrawItem, RenderSnapshot};

use super::GpuError;
use super::math::Mat4;
use super::mesh_cache::{GpuMesh, MeshCache};
use super::pipelines::{PassLayouts, Pipelines, ScenePipelines};
use super::targets::{Samplers, Targets, TextureWithView, placeholder_shadow, shadow_texture};
use super::uniforms::{
    self, BloomUniforms, FrameUniforms, FullscreenUniforms, LightUniform, MAX_LIGHTS,
    ShadowUniforms, SunRaysUniforms,
};

const BLACK: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

const CLEAR_HDR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

struct PreparedDraw {
    mesh: Arc<GpuMesh>,
    bind_group: wgpu::BindGroup,
    _uniform: wgpu::Buffer,
    double_sided: bool,
    additive: bool,
    casts: bool,
}

/// The wgpu-backed renderer for an immutable [`RenderSnapshot`].
///
/// Create it from a device and queue obtained through
/// [`crate::gpu::request_device`] or a host's own wgpu setup, then call
/// [`GpuRenderer::render_to_rgba`] for offline frames or
/// [`GpuRenderer::render_to_surface`] to present a window.
#[derive(Debug)]
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layouts: PassLayouts,
    pipelines: Pipelines,
    samplers: Samplers,
    meshes: MeshCache,
    frame_buffer: wgpu::Buffer,
    light_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    shadow: TextureWithView,
    shadow_size: u32,
    targets: Option<Targets>,
}

impl GpuRenderer {
    /// Creates a renderer on an existing device and queue.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let layouts = PassLayouts::new(&device);
        let pipelines = Pipelines::new(&device, &layouts);
        let samplers = Samplers::new(&device);
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render frame uniforms"),
            size: std::mem::size_of::<FrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let light_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render local lights"),
            size: (MAX_LIGHTS * std::mem::size_of::<LightUniform>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow = placeholder_shadow(&device);
        let frame_bind_group = create_frame_bind_group(
            &device,
            &layouts,
            &frame_buffer,
            &light_buffer,
            &shadow.view,
            &samplers.depth,
        );
        Self {
            device,
            queue,
            layouts,
            pipelines,
            samplers,
            meshes: MeshCache::default(),
            frame_buffer,
            light_buffer,
            frame_bind_group,
            shadow,
            shadow_size: 0,
            targets: None,
        }
    }

    /// The device the renderer records commands on.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The queue the renderer submits to.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Renders one frame offscreen and returns tightly packed RGBA8 pixels.
    ///
    /// The row padding required by `copy_texture_to_buffer` is removed. The
    /// returned buffer is `width * height * 4` bytes, row-major from the top
    /// left, and already sRGB-encoded by the display pass.
    pub fn render_to_rgba(
        &mut self,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, GpuError> {
        self.render_frame(snapshot, width, height, None)?;
        self.read_final_rgba(width, height)
    }

    /// Renders one frame into a host texture view.
    ///
    /// The format must match the view's texture format. sRGB formats receive
    /// linear values and encode in hardware; non-sRGB formats receive the
    /// already encoded display values.
    pub fn render_to_view(
        &mut self,
        snapshot: &RenderSnapshot,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Result<(), GpuError> {
        self.render_frame(snapshot, width, height, Some((view, format)))
    }

    /// Renders one frame into a configured surface and presents it.
    pub fn render_to_surface(
        &mut self,
        snapshot: &RenderSnapshot,
        surface: &wgpu::Surface<'_>,
        config: &wgpu::SurfaceConfiguration,
    ) -> Result<(), GpuError> {
        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            other => {
                return Err(GpuError::Surface(format!(
                    "surface texture acquisition failed: {other:?}"
                )));
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.render_frame(
            snapshot,
            config.width,
            config.height,
            Some((&view, config.format)),
        )?;
        self.queue.present(frame);
        Ok(())
    }

    fn render_frame(
        &mut self,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
        target: Option<(&wgpu::TextureView, wgpu::TextureFormat)>,
    ) -> Result<(), GpuError> {
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidSize { width, height });
        }
        let shadow_size = if snapshot.lighting.shadow_filter_radius > 0.0 {
            snapshot.quality.sun_shadow_map_size
        } else {
            0
        };
        self.set_shadow_size(shadow_size);
        if self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.width != width || targets.height != height)
        {
            self.targets = Some(Targets::new(&self.device, width, height));
        }
        let shadow = uniforms::shadow_state(snapshot, shadow_size);
        let frame = uniforms::frame_uniforms(snapshot, shadow);
        self.queue
            .write_buffer(&self.frame_buffer, 0, bytes_of(&frame));
        let lights: Vec<LightUniform> = snapshot
            .lights
            .iter()
            .take(MAX_LIGHTS)
            .map(|light| uniforms::light_uniform(light, snapshot.quality.quality_level))
            .collect();
        if !lights.is_empty() {
            self.queue
                .write_buffer(&self.light_buffer, 0, bytemuck::cast_slice(&lights));
        }
        let (opaque, transparent) = self.prepare_draws(snapshot);
        let final_pipeline =
            target.map(|(_, format)| self.pipelines.final_pipeline(&self.device, format));
        let shadow_uniform = ShadowUniforms {
            light_view_proj: shadow.matrix.columns,
        };
        let shadow_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render shadow matrix"),
                contents: bytes_of(&shadow_uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let shadow_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render shadow matrix"),
            layout: &self.layouts.shadow,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_buffer.as_entire_binding(),
            }],
        });
        let targets = self.targets.as_ref().ok_or(GpuError::TargetsUnavailable)?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rbx-render frame"),
            });
        if shadow.enabled {
            self.encode_shadow(&mut encoder, &shadow_bind_group, &opaque, &transparent);
        }
        self.encode_scene(&mut encoder, targets, &opaque, &transparent);
        let view_proj = Mat4 {
            columns: frame.view_proj,
        };
        let color_source =
            self.encode_post(&mut encoder, snapshot, targets, width, height, &view_proj);
        self.encode_tonemap(&mut encoder, snapshot, targets, color_source);
        if let (Some((view, format)), Some(pipeline)) = (target, final_pipeline) {
            let decode = format.has_srgb_suffix();
            let uniform = FullscreenUniforms {
                params: [if decode { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            };
            run_fullscreen(
                &mut encoder,
                &self.device,
                "rbx-render final target",
                &pipeline,
                &self.layouts.fullscreen,
                bytes_of(&uniform),
                &[(1, &targets.final_color.view)],
                &[(2, &self.samplers.color)],
                view,
                wgpu::LoadOp::Clear(BLACK),
            );
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    fn set_shadow_size(&mut self, size: u32) {
        if size == self.shadow_size {
            return;
        }
        self.shadow = if size > 0 {
            shadow_texture(&self.device, size)
        } else {
            placeholder_shadow(&self.device)
        };
        self.shadow_size = size;
        self.frame_bind_group = create_frame_bind_group(
            &self.device,
            &self.layouts,
            &self.frame_buffer,
            &self.light_buffer,
            &self.shadow.view,
            &self.samplers.depth,
        );
    }

    fn prepare_draws(
        &mut self,
        snapshot: &RenderSnapshot,
    ) -> (Vec<PreparedDraw>, Vec<PreparedDraw>) {
        let mut opaque = Vec::with_capacity(snapshot.opaque.len());
        for item in &snapshot.opaque {
            if let Some(draw) = self.prepare_draw(item) {
                opaque.push(draw);
            }
        }
        let mut transparent = Vec::with_capacity(snapshot.transparent.len());
        for item in &snapshot.transparent {
            if let Some(draw) = self.prepare_draw(item) {
                transparent.push(draw);
            }
        }
        (opaque, transparent)
    }

    fn prepare_draw(&mut self, item: &DrawItem) -> Option<PreparedDraw> {
        if !item.surface_visible {
            return None;
        }
        let mesh = self.meshes.get(&self.device, &item.geometry)?;
        let uniforms = uniforms::draw_uniforms(item);
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render draw uniforms"),
                contents: bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render draw"),
            layout: &self.layouts.draw,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let additive = item.appearance.material == crate::material::Material::ForceField;
        Some(PreparedDraw {
            mesh,
            bind_group,
            _uniform: buffer,
            double_sided: item.appearance.double_sided,
            additive,
            casts: item.appearance.casts_shadow() && item.effective_transparency <= 0.0,
        })
    }

    fn encode_shadow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shadow_bind_group: &wgpu::BindGroup,
        opaque: &[PreparedDraw],
        transparent: &[PreparedDraw],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render sun shadow"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow.view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.shadow);
        pass.set_bind_group(0, shadow_bind_group, &[]);
        for draw in opaque.iter().chain(transparent).filter(|draw| draw.casts) {
            pass.set_bind_group(1, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..draw.mesh.index_count, 0, 0..1);
        }
    }

    fn encode_scene(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        opaque: &[PreparedDraw],
        transparent: &[PreparedDraw],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.scene.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth.view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.sky);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.draw(0..3, 0..1);
        for draw in opaque {
            pass.set_pipeline(pipeline_for(&self.pipelines.scene, draw, false));
            pass.set_bind_group(1, &draw.bind_group, &[]);
            set_mesh(&mut pass, draw);
        }
        for draw in transparent {
            pass.set_pipeline(pipeline_for(&self.pipelines.scene, draw, true));
            pass.set_bind_group(1, &draw.bind_group, &[]);
            set_mesh(&mut pass, draw);
        }
    }

    fn encode_post<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        snapshot: &RenderSnapshot,
        targets: &'a Targets,
        width: u32,
        height: u32,
        view_proj: &Mat4,
    ) -> &'a wgpu::TextureView {
        clear_texture(encoder, &targets.bloom.view, CLEAR_HDR);
        clear_texture(encoder, &targets.rays.view, CLEAR_HDR);
        let mut color_source: &wgpu::TextureView = &targets.scene.view;
        if uniforms::needs_blur(snapshot) {
            let base = uniforms::blur_uniforms(snapshot, width, height);
            let mut horizontal = base;
            horizontal.params[0] = 1.0;
            horizontal.params[1] = 0.0;
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render blur horizontal",
                &self.pipelines.blur,
                &self.layouts.blur,
                bytes_of(&horizontal),
                &[(1, color_source), (3, &targets.depth.view)],
                &[(2, &self.samplers.color)],
                &targets.a.view,
                wgpu::LoadOp::Clear(CLEAR_HDR),
            );
            let mut vertical = base;
            vertical.params[0] = 0.0;
            vertical.params[1] = 1.0;
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render blur vertical",
                &self.pipelines.blur,
                &self.layouts.blur,
                bytes_of(&vertical),
                &[(1, &targets.a.view), (3, &targets.depth.view)],
                &[(2, &self.samplers.color)],
                &targets.b.view,
                wgpu::LoadOp::Clear(CLEAR_HDR),
            );
            color_source = &targets.b.view;
        }
        let texel = [1.0 / width as f32, 1.0 / height as f32];
        for bloom in uniforms::bloom_effects(snapshot) {
            let sigma = bloom.sigma();
            let bright = BloomUniforms {
                params: [0.0, bloom.threshold, bloom.intensity, sigma],
                texel_dir: [texel[0], texel[1], 0.0, 0.0],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render bloom bright",
                &self.pipelines.bloom,
                &self.layouts.bloom,
                bytes_of(&bright),
                &[(1, color_source)],
                &[(2, &self.samplers.color)],
                &targets.bloom_a.view,
                wgpu::LoadOp::Clear(CLEAR_HDR),
            );
            let horizontal = BloomUniforms {
                params: [1.0, bloom.threshold, bloom.intensity, sigma],
                texel_dir: [1.0, 0.0, texel[0], texel[1]],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render bloom horizontal",
                &self.pipelines.bloom,
                &self.layouts.bloom,
                bytes_of(&horizontal),
                &[(1, &targets.bloom_a.view)],
                &[(2, &self.samplers.color)],
                &targets.bloom_b.view,
                wgpu::LoadOp::Clear(CLEAR_HDR),
            );
            let vertical = BloomUniforms {
                params: [1.0, bloom.threshold, bloom.intensity, sigma],
                texel_dir: [0.0, 1.0, texel[0], texel[1]],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render bloom vertical",
                &self.pipelines.bloom,
                &self.layouts.bloom,
                bytes_of(&vertical),
                &[(1, &targets.bloom_b.view)],
                &[(2, &self.samplers.color)],
                &targets.bloom_a.view,
                wgpu::LoadOp::Clear(CLEAR_HDR),
            );
            let add = FullscreenUniforms {
                params: [0.0, 0.0, 0.0, 0.0],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render bloom accumulate",
                &self.pipelines.fullscreen_add,
                &self.layouts.fullscreen,
                bytes_of(&add),
                &[(1, &targets.bloom_a.view)],
                &[(2, &self.samplers.color)],
                &targets.bloom.view,
                wgpu::LoadOp::Load,
            );
        }
        let effects = uniforms::sun_ray_effects(snapshot);
        if !effects.is_empty()
            && let Some((u, v)) = uniforms::sun_screen_position(snapshot, view_proj)
        {
            let sun_color = snapshot.lighting.celestial.sun_color;
            for effect in effects {
                let radius = effect.radius(rbx_math::Vector2::new(width as f32, height as f32));
                let uniforms = SunRaysUniforms {
                    sun_screen: [u, v, effect.intensity, radius],
                    params: [width as f32, height as f32, radius, 0.0],
                    sun_color: [sun_color.r, sun_color.g, sun_color.b, 0.0],
                };
                run_fullscreen(
                    encoder,
                    &self.device,
                    "rbx-render sun rays",
                    &self.pipelines.sun_rays,
                    &self.layouts.sun_rays,
                    bytes_of(&uniforms),
                    &[(1, &targets.depth.view)],
                    &[(2, &self.samplers.depth)],
                    &targets.rays.view,
                    wgpu::LoadOp::Load,
                );
            }
        }
        color_source
    }

    fn encode_tonemap(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        snapshot: &RenderSnapshot,
        targets: &Targets,
        color_source: &wgpu::TextureView,
    ) {
        let uniforms = uniforms::tonemap_uniforms(snapshot);
        run_fullscreen(
            encoder,
            &self.device,
            "rbx-render tonemap",
            &self.pipelines.tonemap,
            &self.layouts.tonemap,
            bytes_of(&uniforms),
            &[
                (1, color_source),
                (2, &targets.bloom.view),
                (3, &targets.rays.view),
            ],
            &[(4, &self.samplers.color)],
            &targets.final_color.view,
            wgpu::LoadOp::Clear(BLACK),
        );
    }

    fn read_final_rgba(&self, width: u32, height: u32) -> Result<Vec<u8>, GpuError> {
        let targets = self.targets.as_ref().ok_or(GpuError::TargetsUnavailable)?;
        let unpadded = (width as usize) * 4;
        let padded = unpadded.div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render readback"),
            size: (padded * height as usize) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rbx-render readback"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &targets.final_color.texture,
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
        self.queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| GpuError::Readback(format!("device poll failed: {error}")))?;
        receiver
            .recv()
            .map_err(|error| GpuError::Readback(format!("map callback dropped: {error}")))?
            .map_err(|error| GpuError::Readback(format!("buffer map failed: {error}")))?;
        let mapped = slice
            .get_mapped_range()
            .map_err(|error| GpuError::Readback(format!("buffer view failed: {error}")))?;
        let mut pixels = Vec::with_capacity(unpadded * height as usize);
        for row in 0..height as usize {
            let start = row * padded;
            pixels.extend_from_slice(&mapped[start..start + unpadded]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(pixels)
    }
}

fn create_frame_bind_group(
    device: &wgpu::Device,
    layouts: &PassLayouts,
    frame_buffer: &wgpu::Buffer,
    light_buffer: &wgpu::Buffer,
    shadow_view: &wgpu::TextureView,
    depth_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rbx-render frame"),
        layout: &layouts.frame,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: light_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(depth_sampler),
            },
        ],
    })
}

fn pipeline_for<'a>(
    scene: &'a ScenePipelines,
    draw: &PreparedDraw,
    transparent: bool,
) -> &'a wgpu::RenderPipeline {
    if transparent {
        match (draw.additive, draw.double_sided) {
            (true, true) => &scene.additive_double,
            (true, false) => &scene.additive,
            (false, true) => &scene.transparent_double,
            (false, false) => &scene.transparent,
        }
    } else if draw.double_sided {
        &scene.opaque_double
    } else {
        &scene.opaque
    }
}

fn set_mesh(pass: &mut wgpu::RenderPass<'_>, draw: &PreparedDraw) {
    pass.set_vertex_buffer(0, draw.mesh.vertex_buffer.slice(..));
    pass.set_index_buffer(draw.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..draw.mesh.index_count, 0, 0..1);
}

#[allow(clippy::too_many_arguments)]
fn run_fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    label: &str,
    pipeline: &wgpu::RenderPipeline,
    layout: &wgpu::BindGroupLayout,
    uniform_text: &[u8],
    textures: &[(u32, &wgpu::TextureView)],
    samplers: &[(u32, &wgpu::Sampler)],
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) {
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: uniform_text,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: uniform.as_entire_binding(),
    }];
    for (binding, texture) in textures {
        entries.push(wgpu::BindGroupEntry {
            binding: *binding,
            resource: wgpu::BindingResource::TextureView(texture),
        });
    }
    for (binding, sampler) in samplers {
        entries.push(wgpu::BindGroupEntry {
            binding: *binding,
            resource: wgpu::BindingResource::Sampler(sampler),
        });
    }
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.draw(0..3, 0..1);
}

fn clear_texture(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, color: wgpu::Color) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("rbx-render clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}

#[cfg(test)]
mod tests {
    use super::CLEAR_HDR;

    #[test]
    fn final_format_is_readback_friendly() {
        assert_eq!(
            super::super::pipelines::FINAL_FORMAT,
            wgpu::TextureFormat::Rgba8Unorm
        );
    }

    #[test]
    fn every_compiled_shader_is_in_the_registry() {
        for name in [
            "scene",
            "shadow",
            "sky",
            "blur",
            "bloom",
            "fullscreen",
            "sun_rays",
            "tonemap",
        ] {
            let def = super::super::shaders::shader(name);
            assert_eq!(def.name, name);
        }
    }

    #[test]
    fn clear_hdr_is_transparent_black() {
        assert_eq!(CLEAR_HDR.a, 0.0);
    }
}
