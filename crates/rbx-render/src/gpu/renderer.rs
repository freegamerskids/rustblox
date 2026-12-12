//! The wgpu renderer: offscreen targets, mesh passes, sun shadows, post
//! effects and the RGBA readback entry point.

use std::sync::Arc;

use bytemuck::bytes_of;
use wgpu::util::DeviceExt;

use rbx_math::{CFrame, Vector3};

use crate::RenderId;
use crate::decal::{face_basis, face_corners, face_normal_direction};
use crate::grass::{GRASS_GENERATION_MARGIN, GrassWind, build_grass_mesh};
use crate::material::Material;
use crate::material_texture::MaterialTextures;
use crate::mesh::MeshData;
use crate::scene::{Appearance, DecalDraw, DrawItem, Geometry, RenderSnapshot, TerrainDraw};

use super::GpuError;
use super::clouds::CloudNoise;
use super::local_shadow::LocalShadowPass;
use super::math::Mat4;
use super::mesh_cache::{GpuEffectVertex, GpuGrassMesh, GpuMesh, MeshCache, upload_grass};
use super::overlay::{ImageHandle, OverlayPass, OverlaySubmission, OverlayTextures};
use super::pipelines::{FINAL_FORMAT, PassLayouts, Pipelines, ScenePipelines};
use super::sky::SkyTextures;
use super::ssao::SsaoChain;
use super::targets::{Samplers, ShadowTargets, Targets, placeholder_shadow, shadow_texture};
use super::texture_cache::TextureCache;
use super::uniforms::{
    self, CloudUniforms, EffectUniforms, FrameUniforms, FullscreenUniforms,
    HighlightCompositeUniforms, HighlightDilateUniforms, LightUniform, MAX_UPLOAD_LIGHTS,
    ShadowUniforms, SunRaysUniforms,
};
use super::volumes::Volumes;
use super::world_gui::{WorldGuiPass, WorldGuiSubmission};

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
    id: RenderId,
    mesh: Arc<GpuMesh>,
    bind_group: wgpu::BindGroup,
    texture: Arc<wgpu::BindGroup>,
    _uniform: wgpu::Buffer,
    double_sided: bool,
    /// ForceField: drawn with the hexagon additive pipeline.
    forcefield: bool,
    /// Glass: drawn in the refraction pass after the rest of the scene.
    glass: bool,
    casts: bool,
    /// Whether the surface's `SurfaceAppearance` alpha-test can discard
    /// fragments. The SSAO depth prepass has no texture bindings, so those
    /// draws stay out of it rather than write depth for discarded texels.
    alpha_tested: bool,
    decals: Vec<PreparedDecal>,
}

/// One decal quad ready for the scene pass.
struct PreparedDecal {
    draw: PreparedDraw,
    transparent: bool,
}

struct PreparedTerrain {
    mesh: Arc<GpuMesh>,
    bind_group: wgpu::BindGroup,
    _uniform: wgpu::Buffer,
    water: bool,
    casts: bool,
}

/// One frame's animated grass blades ready for the scene and shadow passes.
struct PreparedGrass {
    mesh: Arc<GpuGrassMesh>,
    bind_group: wgpu::BindGroup,
    _uniform: wgpu::Buffer,
    casts: bool,
}

/// Optional scene-pass attachments: the animated grass blades and the cloud
/// composite bind group. Bundling them keeps the pass signature stable as
/// subsystems add optional draws.
struct SceneExtras<'a> {
    grass: Option<&'a PreparedGrass>,
    cloud_composite: Option<&'a wgpu::BindGroup>,
}

/// The generated blade mesh, kept until the camera, terrain or settings move
/// far enough to need a new one.
#[derive(Debug)]
struct GrassCache {
    center: Vector3,
    terrain: Vec<(u64, usize)>,
    grass_length: u32,
    mesh: Option<Arc<GpuGrassMesh>>,
}

/// One effect draw item's geometry and texture binding.
struct PreparedEffect {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    bind_group: wgpu::BindGroup,
}

#[derive(Debug)]
/// The uploaded material atlases, keyed by the CPU atlases' identity.
struct MaterialImages {
    key: usize,
    diffuse: Arc<super::texture_cache::GpuImage>,
    normal: Arc<super::texture_cache::GpuImage>,
    specular: Arc<super::texture_cache::GpuImage>,
    terrain: wgpu::BindGroup,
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
    textures: TextureCache,
    sky: SkyTextures,
    cloud_buffer: wgpu::Buffer,
    cloud_bind_group: wgpu::BindGroup,
    materials: MaterialImages,
    default_materials: Option<Arc<MaterialTextures>>,
    frame_key: (u32, u64, usize, u64, u64, u64),
    frame_buffer: wgpu::Buffer,
    light_buffer: wgpu::Buffer,
    volumes: Volumes,
    frame_bind_group: wgpu::BindGroup,
    shadow: ShadowTargets,
    shadow_size: u32,
    local_shadow: LocalShadowPass,
    elapsed_time: f32,
    grass: Option<GrassCache>,
    targets: Option<Targets>,
    ssao: SsaoChain,
    overlay: OverlayPass,
    world_gui: WorldGuiPass,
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
            size: (MAX_UPLOAD_LIGHTS * std::mem::size_of::<LightUniform>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let volumes = Volumes::new(&device);
        let shadow = placeholder_shadow(&device);
        let ssao = SsaoChain::new(&device, &queue);
        let local_shadow = LocalShadowPass::new(&device, &layouts);
        let overlay = OverlayPass::new(&device, &queue);
        let world_gui = WorldGuiPass::new(&device);
        let mut textures = TextureCache::default();
        let sky = SkyTextures::new(&device, &queue, &mut textures);
        let clouds = CloudNoise::new(&device, &queue);
        let cloud_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render cloud uniforms"),
            size: std::mem::size_of::<CloudUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cloud_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render clouds"),
            layout: &layouts.cloud,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: cloud_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(clouds.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&samplers.effects),
                },
            ],
        });
        let material_white = textures.material_placeholder(&device, &queue, false);
        let terrain = create_terrain_bind_group(
            &device,
            &layouts.terrain_detail,
            material_white.view(),
            material_white.view(),
        );
        let materials = MaterialImages {
            key: 0,
            diffuse: Arc::clone(&material_white),
            normal: Arc::clone(&material_white),
            specular: Arc::clone(&material_white),
            terrain,
        };
        let frame_bind_group = create_frame_bind_group(
            &device,
            &layouts,
            &frame_buffer,
            &light_buffer,
            &shadow.depth.view,
            &samplers.depth,
            &shadow.transmittance.view,
            &samplers.color,
            &sky,
            &materials,
            &samplers.color,
            ssao.output_view(),
            local_shadow.uniform_buffer(),
            local_shadow.texture_view(),
            &volumes,
        );
        Self {
            device,
            queue,
            layouts,
            pipelines,
            samplers,
            meshes: MeshCache::default(),
            textures,
            sky,
            cloud_buffer,
            cloud_bind_group,
            materials,
            default_materials: None,
            frame_key: (0, 0, 0, 0, 0, 0),
            frame_buffer,
            light_buffer,
            volumes,
            frame_bind_group,
            shadow,
            shadow_size: 0,
            local_shadow,
            elapsed_time: 0.0,
            grass: None,
            targets: None,
            ssao,
            overlay,
            world_gui,
        }
    }

    /// The composite openness texture, for the SSAO acceptance test.
    #[cfg(test)]
    pub(crate) fn ssao_texture(&self) -> Option<&wgpu::Texture> {
        self.ssao.composite_texture()
    }

    /// The device the renderer records commands on.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The queue the renderer submits to.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Uploads a straight-alpha RGBA8 image for overlay [`ImageHandle`]s.
    ///
    /// The overlay pass samples the texture when a command references the
    /// same handle. Existing handles are rewritten in place while their size
    /// is unchanged.
    pub fn upload_overlay_image(
        &mut self,
        handle: ImageHandle,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), GpuError> {
        self.overlay
            .upload_image(handle, width, height, rgba)
            .map_err(GpuError::from)
    }

    /// Removes an uploaded overlay image and returns whether it existed.
    pub fn remove_overlay_image(&mut self, handle: ImageHandle) -> bool {
        self.overlay.remove_image(handle)
    }

    /// Removes every uploaded overlay image.
    pub fn clear_overlay_images(&mut self) {
        self.overlay.clear_images();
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
        self.render_to_rgba_with_overlay(snapshot, width, height, None)
    }

    /// Renders one frame and an optional 2D overlay offscreen.
    ///
    /// The overlay is encoded after the tonemap and colour-correction pass and
    /// before the RGBA readback, so it is part of the returned pixels. The
    /// submission's frame must be prepared for `width` × `height`.
    pub fn render_to_rgba_with_overlay(
        &mut self,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
        overlay: Option<OverlaySubmission<'_>>,
    ) -> Result<Vec<u8>, GpuError> {
        self.render_to_rgba_with_overlay_and_world(snapshot, width, height, overlay, None)
    }

    /// Renders one frame with a 2D overlay and world-space GUI canvases.
    pub fn render_to_rgba_with_overlay_and_world(
        &mut self,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
        overlay: Option<OverlaySubmission<'_>>,
        world: Option<&WorldGuiSubmission<'_>>,
    ) -> Result<Vec<u8>, GpuError> {
        self.render_frame(snapshot, width, height, None, overlay, world)?;
        self.read_final_rgba(width, height)
    }

    /// Reads the current display target back as tightly packed RGBA8 pixels.
    ///
    /// The row padding required by `copy_texture_to_buffer` is removed. This
    /// is the readback half of [`Self::render_to_rgba_with_overlay`], exposed
    /// so a host that profiles render submission and readback separately can
    /// time each part without changing the pixels.
    pub fn read_back_rgba(&mut self, width: u32, height: u32) -> Result<Vec<u8>, GpuError> {
        self.read_final_rgba(width, height)
    }

    /// Renders one frame and an optional 2D overlay offscreen without reading
    /// the final image back.
    ///
    /// This runs the same passes as [`Self::render_to_rgba_with_overlay`] and
    /// leaves the result in the renderer's display target. Headless hosts use
    /// it for frames that are not captured, so only captured frames pay for
    /// the readback.
    pub fn render_to_offscreen_with_overlay(
        &mut self,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
        overlay: Option<OverlaySubmission<'_>>,
    ) -> Result<(), GpuError> {
        self.render_to_offscreen_with_overlay_and_world(snapshot, width, height, overlay, None)
    }

    /// Renders one frame offscreen with a 2D overlay and world GUI canvases.
    pub fn render_to_offscreen_with_overlay_and_world(
        &mut self,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
        overlay: Option<OverlaySubmission<'_>>,
        world: Option<&WorldGuiSubmission<'_>>,
    ) -> Result<(), GpuError> {
        self.render_frame(snapshot, width, height, None, overlay, world)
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
        self.render_to_view_with_overlay(snapshot, view, format, width, height, None)
    }

    /// Renders one frame and an optional 2D overlay into a host texture view.
    pub fn render_to_view_with_overlay(
        &mut self,
        snapshot: &RenderSnapshot,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        overlay: Option<OverlaySubmission<'_>>,
    ) -> Result<(), GpuError> {
        self.render_frame(snapshot, width, height, Some((view, format)), overlay, None)
    }

    /// Renders one frame with an overlay and world GUI canvases into a view.
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_view_with_overlay_and_world(
        &mut self,
        snapshot: &RenderSnapshot,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        overlay: Option<OverlaySubmission<'_>>,
        world: Option<&WorldGuiSubmission<'_>>,
    ) -> Result<(), GpuError> {
        self.render_frame(
            snapshot,
            width,
            height,
            Some((view, format)),
            overlay,
            world,
        )
    }

    /// Renders one frame into a configured surface and presents it.
    pub fn render_to_surface(
        &mut self,
        snapshot: &RenderSnapshot,
        surface: &wgpu::Surface<'_>,
        config: &wgpu::SurfaceConfiguration,
    ) -> Result<(), GpuError> {
        self.render_to_surface_with_overlay(snapshot, surface, config, None)
    }

    /// Renders one frame and an optional 2D overlay into a surface, then
    /// presents it.
    pub fn render_to_surface_with_overlay(
        &mut self,
        snapshot: &RenderSnapshot,
        surface: &wgpu::Surface<'_>,
        config: &wgpu::SurfaceConfiguration,
        overlay: Option<OverlaySubmission<'_>>,
    ) -> Result<(), GpuError> {
        self.render_to_surface_with_overlay_and_world(snapshot, surface, config, overlay, None)
    }

    /// Renders one frame with an overlay and world GUI canvases, then presents.
    pub fn render_to_surface_with_overlay_and_world(
        &mut self,
        snapshot: &RenderSnapshot,
        surface: &wgpu::Surface<'_>,
        config: &wgpu::SurfaceConfiguration,
        overlay: Option<OverlaySubmission<'_>>,
        world: Option<&WorldGuiSubmission<'_>>,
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
            overlay,
            world,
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
        overlay: Option<OverlaySubmission<'_>>,
        world: Option<&WorldGuiSubmission<'_>>,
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
        self.elapsed_time = (self.elapsed_time
            + crate::finite_or(snapshot.frame_delta, 0.0).max(0.0))
        .rem_euclid(3600.0);
        if self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.width != width || targets.height != height)
        {
            self.targets = Some(Targets::new(&self.device, width, height));
        }
        self.ensure_content(snapshot);
        self.ssao.prepare(&self.device, snapshot, width, height);
        self.local_shadow
            .prepare(&self.device, &self.queue, snapshot, &self.layouts);
        self.volumes
            .light_grid
            .upload(&self.device, &self.queue, snapshot.light_grid.as_deref());
        self.volumes
            .clusters
            .upload(&self.queue, snapshot.clusters.as_deref());
        self.refresh_frame_bind_group();
        let shadow = uniforms::shadow_state(snapshot, shadow_size);
        let frame = uniforms::frame_uniforms(snapshot, shadow, self.elapsed_time, width, height);
        self.queue
            .write_buffer(&self.frame_buffer, 0, bytes_of(&frame));
        let mut shadow_slots = vec![-1_i32; snapshot.lights.len()];
        for (slot, &light_index) in self.local_shadow.plan().slots.iter().enumerate() {
            if let Some(assigned) = shadow_slots.get_mut(light_index) {
                *assigned = slot as i32;
            }
        }
        let lights: Vec<LightUniform> = snapshot
            .lights
            .iter()
            .take(MAX_UPLOAD_LIGHTS)
            .enumerate()
            .map(|(index, light)| {
                uniforms::light_uniform(
                    light,
                    snapshot.quality.quality_level,
                    shadow_slots.get(index).copied().unwrap_or(-1),
                )
            })
            .collect();
        if !lights.is_empty() {
            self.queue
                .write_buffer(&self.light_buffer, 0, bytemuck::cast_slice(&lights));
        }
        let (opaque, transparent, terrain) = self.prepare_draws(snapshot);
        let grass = self.prepare_grass(snapshot);
        let (effect_uniforms, effects) = self.prepare_effects(snapshot);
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
            self.encode_shadow(
                &mut encoder,
                &shadow_bind_group,
                &opaque,
                &transparent,
                &terrain,
                grass.as_ref(),
            );
        }
        if self.ssao.is_active() {
            let ssao_draws: Vec<(&GpuMesh, &wgpu::BindGroup)> = opaque
                .iter()
                .filter(|draw| !draw.alpha_tested)
                .map(|draw| (&*draw.mesh, &draw.bind_group))
                .collect();
            let ssao_terrain: Vec<(&GpuMesh, &wgpu::BindGroup)> = terrain
                .iter()
                .filter(|draw| !draw.water)
                .map(|draw| (&*draw.mesh, &draw.bind_group))
                .collect();
            self.ssao.encode(
                &self.device,
                &mut encoder,
                &self.pipelines.ssao,
                &self.layouts,
                &self.samplers,
                &self.frame_bind_group,
                &ssao_draws,
                &ssao_terrain,
            );
        }
        let cloud_composite = if snapshot.clouds.is_some_and(|clouds| clouds.enabled) {
            let uniform = uniforms::cloud_uniforms(
                snapshot.clouds.as_ref().expect("clouds checked above"),
                self.elapsed_time,
            );
            self.queue
                .write_buffer(&self.cloud_buffer, 0, bytes_of(&uniform));
            Some(self.encode_clouds(&mut encoder, targets))
        } else {
            None
        };
        if self.local_shadow.plan().active {
            self.encode_local_shadows(
                &mut encoder,
                &opaque,
                &transparent,
                &terrain,
                grass.as_ref(),
            );
        }
        self.encode_scene(
            &mut encoder,
            targets,
            &opaque,
            &transparent,
            &terrain,
            SceneExtras {
                grass: grass.as_ref(),
                cloud_composite: cloud_composite.as_ref(),
            },
        );
        if transparent.iter().any(|draw| draw.glass) {
            // Glass reads the resolved scene: copy the colour aside and hand
            // it, plus the scene depth, to the refraction pass.
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &targets.scene.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &targets.a.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: targets.width,
                    height: targets.height,
                    depth_or_array_layers: 1,
                },
            );
            let source = self.glass_source_bind_group(&targets.a.view, &targets.depth.view);
            self.encode_glass(&mut encoder, targets, &source, &transparent);
        }
        if let Some(effect_uniforms) = &effect_uniforms {
            self.encode_effects(&mut encoder, targets, effect_uniforms, &effects);
        }
        let view_proj = Mat4 {
            columns: frame.view_proj,
        };
        let color_source =
            self.encode_post(&mut encoder, snapshot, targets, width, height, &view_proj);
        self.encode_tonemap(&mut encoder, snapshot, targets, color_source);
        // Highlight fills and outlines are display-referred overlays, so they
        // composite into the encoded display target after the tonemap; post
        // effects and the tone curve do not shift their authored colours.
        self.encode_highlights(&mut encoder, snapshot, targets, &opaque, &transparent);
        if let Some(submission) = world {
            self.world_gui.prepare_canvases(
                &self.device,
                &self.queue,
                &mut self.overlay,
                submission,
            )?;
            self.world_gui.encode(
                &self.device,
                &mut encoder,
                &targets.final_color.view,
                &targets.depth.view,
                width,
                height,
                frame.view_proj,
                submission,
            );
        }
        if let Some(submission) = overlay
            && !submission.frame.is_empty()
        {
            self.overlay
                .try_set_glyph_atlas(submission.glyphs.atlas())
                .map_err(GpuError::from)?;
            self.overlay
                .encode(
                    &mut encoder,
                    &targets.final_color.view,
                    FINAL_FORMAT,
                    (width, height),
                    submission.frame,
                    &OverlayTextures::new(),
                )
                .map_err(GpuError::from)?;
        }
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

    /// Uploads the frame's material atlases and sky textures when their
    /// identities changed.
    fn ensure_content(&mut self, snapshot: &RenderSnapshot) {
        let materials = snapshot.materials.clone().unwrap_or_else(|| {
            Arc::clone(
                self.default_materials
                    .get_or_insert_with(|| Arc::new(MaterialTextures::procedural())),
            )
        });
        let key = Arc::as_ptr(&materials) as usize;
        if self.materials.key != key {
            let diffuse = self.textures.material_array(
                &self.device,
                &self.queue,
                Some(materials.diffuse()),
                false,
            );
            let normal = self.textures.material_array(
                &self.device,
                &self.queue,
                Some(materials.normal()),
                false,
            );
            let specular = self.textures.material_array(
                &self.device,
                &self.queue,
                Some(materials.specular()),
                false,
            );
            let terrain = materials.terrain();
            let terrain_side = match terrain.map(crate::TerrainAxis::Side) {
                Some(map) => {
                    self.textures
                        .material_array(&self.device, &self.queue, Some(map), false)
                }
                None => Arc::clone(&diffuse),
            };
            let terrain_bottom = match terrain.map(crate::TerrainAxis::Bottom) {
                Some(map) => {
                    self.textures
                        .material_array(&self.device, &self.queue, Some(map), false)
                }
                None => Arc::clone(&diffuse),
            };
            let terrain_bind_group = create_terrain_bind_group(
                &self.device,
                &self.layouts.terrain_detail,
                terrain_side.view(),
                terrain_bottom.view(),
            );
            self.materials = MaterialImages {
                key,
                diffuse,
                normal,
                specular,
                terrain: terrain_bind_group,
            };
        }
        self.sky.update(
            &self.device,
            &self.queue,
            &mut self.textures,
            snapshot.sky.as_ref(),
        );
    }

    /// Recreates the frame bind group when the shadow map, sky, material,
    /// SSAO output or lighting-volume resources changed.
    fn refresh_frame_bind_group(&mut self) {
        let key = (
            self.shadow_size,
            self.sky.generation(),
            self.materials.key,
            self.ssao.generation(),
            self.local_shadow.generation(),
            self.volumes.generation(),
        );
        if key == self.frame_key {
            return;
        }
        self.frame_key = key;
        self.frame_bind_group = create_frame_bind_group(
            &self.device,
            &self.layouts,
            &self.frame_buffer,
            &self.light_buffer,
            &self.shadow.depth.view,
            &self.samplers.depth,
            &self.shadow.transmittance.view,
            &self.samplers.color,
            &self.sky,
            &self.materials,
            &self.samplers.color,
            self.ssao.output_view(),
            self.local_shadow.uniform_buffer(),
            self.local_shadow.texture_view(),
            &self.volumes,
        );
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
    }

    fn prepare_draws(
        &mut self,
        snapshot: &RenderSnapshot,
    ) -> (Vec<PreparedDraw>, Vec<PreparedDraw>, Vec<PreparedTerrain>) {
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
        let mut terrain = Vec::with_capacity(snapshot.terrain.len());
        for draw in &snapshot.terrain {
            if let Some(prepared) = self.prepare_terrain(draw, snapshot.water) {
                terrain.push(prepared);
            }
        }
        (opaque, transparent, terrain)
    }

    /// Builds this frame's animated grass blades.
    ///
    /// The blade mesh is generated over the terrain the frame already carries
    /// and cached until the camera moves half the generation margin, the
    /// terrain changes or `GrassLength` changes. The wind and time uniforms are
    /// rebuilt every frame, so the blades sway without regenerating geometry.
    fn prepare_grass(&mut self, snapshot: &RenderSnapshot) -> Option<PreparedGrass> {
        let decoration = snapshot.decoration;
        if !decoration.enabled || decoration.grass_length <= 0.0 {
            return None;
        }
        let camera = snapshot.camera_position();
        let terrain: Vec<(u64, usize)> = snapshot
            .terrain
            .iter()
            .filter(|draw| !draw.water)
            .map(|draw| (draw.key, Arc::as_ptr(&draw.mesh) as usize))
            .collect();
        let grass_length = decoration.grass_length.to_bits();
        let rebuild_distance = GRASS_GENERATION_MARGIN * 0.5;
        let stale = self.grass.as_ref().is_none_or(|cache| {
            let dx = cache.center.x - camera.x;
            let dz = cache.center.z - camera.z;
            dx * dx + dz * dz > rebuild_distance * rebuild_distance
                || cache.grass_length != grass_length
                || cache.terrain != terrain
        });
        if stale {
            let mesh = build_grass_mesh(&snapshot.terrain, camera, decoration.grass_length);
            let uploaded = upload_grass(&self.device, &mesh).map(Arc::new);
            self.grass = Some(GrassCache {
                center: camera,
                terrain,
                grass_length,
                mesh: uploaded,
            });
        }
        let mesh = Arc::clone(self.grass.as_ref()?.mesh.as_ref()?);
        let uniforms = uniforms::grass_uniforms(
            GrassWind::from_global_wind(decoration.wind),
            self.elapsed_time,
            camera,
        );
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render grass uniform"),
                contents: bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render grass"),
            layout: &self.layouts.grass,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Some(PreparedGrass {
            mesh,
            bind_group,
            _uniform: buffer,
            casts: true,
        })
    }

    /// Uploads every non-empty effect draw item and builds its texture
    /// binding, plus the frame's view/projection uniform.
    fn prepare_effects(
        &mut self,
        snapshot: &RenderSnapshot,
    ) -> (Option<wgpu::BindGroup>, Vec<PreparedEffect>) {
        if snapshot.effects.iter().all(|draw| draw.is_empty()) {
            return (None, Vec::new());
        }
        let uniforms: EffectUniforms = uniforms::effect_uniforms(snapshot);
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render effects uniform"),
                contents: bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let uniform_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render effects uniform"),
            layout: &self.layouts.effects,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let mut prepared = Vec::with_capacity(snapshot.effects.len());
        for draw in &snapshot.effects {
            if draw.is_empty() {
                continue;
            }
            let vertices: Vec<GpuEffectVertex> = draw
                .vertices
                .iter()
                .map(GpuEffectVertex::from_vertex)
                .collect();
            let vertex_buffer = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("rbx-render effects vertices"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            let index_buffer = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("rbx-render effects indices"),
                    contents: bytemuck::cast_slice(&draw.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
            let texture = self.textures.effect_bind_group(
                &self.device,
                &self.queue,
                &self.layouts.effects_texture,
                &self.samplers.color,
                &self.samplers.effects,
                &self.samplers.effects,
                draw.texture.as_ref(),
                draw.detail_texture.as_ref(),
                draw.warp_texture.as_ref(),
            );
            prepared.push(PreparedEffect {
                vertex_buffer,
                index_buffer,
                index_count: draw.indices.len() as u32,
                bind_group: (*texture).clone(),
            });
        }
        (Some(uniform_bind_group), prepared)
    }

    fn prepare_terrain(
        &mut self,
        draw: &TerrainDraw,
        water: crate::scene::WaterAppearance,
    ) -> Option<PreparedTerrain> {
        let mesh = self.meshes.get_terrain(&self.device, &draw.mesh)?;
        let uniforms = uniforms::terrain_draw_uniforms(draw, water);
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render terrain uniforms"),
                contents: bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render terrain"),
            layout: &self.layouts.draw,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Some(PreparedTerrain {
            mesh,
            bind_group,
            _uniform: buffer,
            water: draw.water,
            casts: !draw.water,
        })
    }

    fn prepare_draw(&mut self, item: &DrawItem) -> Option<PreparedDraw> {
        if !item.surface_visible {
            return None;
        }
        let mesh = self.meshes.get(&self.device, &item.geometry)?;
        // A SurfaceAppearance owns the map roles when present; otherwise a
        // MaterialVariant's maps override the part's texture per channel,
        // falling back to it where the variant has no map of its own.
        let surface = item.surface.as_ref();
        let variant = item
            .material_maps
            .as_ref()
            .filter(|_| item.surface.is_none());
        let base = variant
            .and_then(|maps| maps.color.as_ref())
            .or(item.texture.as_ref());
        let normal = surface
            .and_then(|surface| surface.normal.as_ref())
            .or_else(|| variant.and_then(|maps| maps.normal.as_ref()));
        let roughness = surface
            .and_then(|surface| surface.roughness.as_ref())
            .or_else(|| variant.and_then(|maps| maps.roughness.as_ref()));
        let metalness = surface
            .and_then(|surface| surface.metalness.as_ref())
            .or_else(|| variant.and_then(|maps| maps.metalness.as_ref()));
        let emissive = surface
            .and_then(|surface| surface.emissive.as_ref())
            .or_else(|| variant.and_then(|maps| maps.emissive.as_ref()));
        let forcefield = item.appearance.material == crate::material::Material::ForceField;
        let glass = item.appearance.material == crate::material::Material::Glass;
        let texture = if glass {
            // The glass pass samples one map through its own two-entry group;
            // the material group's seven bindings would push the pass over the
            // per-stage sampled-texture limit once SSAO's texture is counted.
            let image = self.textures.get(&self.device, &self.queue, base, false);
            Arc::new(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rbx-render glass texture"),
                layout: &self.layouts.glass_texture,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(image.view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.samplers.color),
                    },
                ],
            }))
        } else {
            self.textures.material_bind_group(
                &self.device,
                &self.queue,
                &self.layouts.scene_texture,
                &self.samplers.color,
                base,
                normal,
                roughness,
                metalness,
                emissive,
            )
        };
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
        let mut decals = Vec::new();
        for decal in &item.decals {
            if let Some(prepared) = self.prepare_decal(item, decal) {
                decals.push(prepared);
            }
        }
        Some(PreparedDraw {
            id: item.id,
            mesh,
            bind_group,
            texture,
            _uniform: buffer,
            double_sided: item.appearance.double_sided,
            forcefield,
            glass,
            casts: item.appearance.casts_shadow() && item.effective_transparency < 1.0,
            alpha_tested: item.surface.as_ref().is_some_and(|surface| {
                surface.alpha_mode == crate::scene::SurfaceAlphaMode::Transparency
            }),
            decals,
        })
    }

    fn prepare_decal(&mut self, item: &DrawItem, decal: &DecalDraw) -> Option<PreparedDecal> {
        let texture_data = decal.texture.clone()?;
        let size = item.geometry.size();
        let face_size = Vector3::new(
            size.x * decal.face_scale.x,
            size.y * decal.face_scale.y,
            size.z,
        );
        let corners = face_corners(decal.face, face_size);
        let normal = face_normal_direction(decal.face);
        let offset = normal * (0.001 + decal.depth_bias);
        let positions: Vec<_> = corners.iter().map(|corner| *corner + offset).collect();
        let normals = vec![normal; 4];
        let uvs = decal.uvs.to_vec();
        // The face corner order is not uniformly counter-clockwise around the
        // outward normal: the six face bases alternate handedness. Winding the
        // quad outward keeps the decal's front face lit by its own normal.
        let basis = face_basis(decal.face, face_size);
        let outward = basis.u_axis.cross(basis.v_axis).dot(normal) >= 0.0;
        let indices = if outward {
            vec![0, 1, 2, 0, 2, 3]
        } else {
            vec![0, 2, 1, 0, 3, 2]
        };
        let mesh = Arc::new(MeshData::new(positions, normals, uvs, indices).ok()?);
        let mesh_size = mesh.bounds.size();
        // The mesh pipeline normalises an imported mesh around its bounds
        // centre; a decal's quad is authored in part-local coordinates, so
        // translate the frame by that centre to cancel it.
        let decal_center = mesh.bounds.center();
        let appearance = Appearance {
            color: decal.color,
            material: Material::Plastic,
            transparency: decal.effective_transparency,
            local_transparency_modifier: 0.0,
            reflectance: 0.0,
            cast_shadow: false,
            double_sided: true,
        };
        let fake = DrawItem {
            id: decal.id,
            path: decal.path.clone(),
            creation_order: decal.creation_order,
            cframe: item.cframe * CFrame::from_position(decal_center),
            geometry: Geometry::Mesh {
                mesh: Arc::clone(&mesh),
                size: mesh_size,
            },
            texture: Some(texture_data),
            appearance,
            surface: None,
            material_maps: None,
            surface_visible: true,
            effective_transparency: decal.effective_transparency,
            bounds: item.bounds,
            sort_depth: item.sort_depth,
            sort_distance_squared: item.sort_distance_squared,
            decals: Vec::new(),
        };
        let gpu_mesh = self.meshes.get(&self.device, &fake.geometry)?;
        let texture = self.textures.material_bind_group(
            &self.device,
            &self.queue,
            &self.layouts.scene_texture,
            &self.samplers.color,
            fake.texture.as_ref(),
            None,
            None,
            None,
            None,
        );
        let mut uniforms = uniforms::draw_uniforms(&fake);
        // A tiled `Texture` overlay samples tile units on its face and detiles
        // like the reference's decal path; `texture_params.w` carries that.
        uniforms.texture_params[3] = 1.0;
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render decal uniforms"),
                contents: bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render decal"),
            layout: &self.layouts.draw,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Some(PreparedDecal {
            draw: PreparedDraw {
                id: fake.id,
                mesh: gpu_mesh,
                bind_group,
                texture,
                _uniform: buffer,
                double_sided: true,
                forcefield: false,
                glass: false,
                casts: false,
                alpha_tested: false,
                decals: Vec::new(),
            },
            // Decals are surface overlays: their texture alpha blends over the
            // part even when the instance's own `Transparency` is zero.
            transparent: true,
        })
    }

    fn encode_shadow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shadow_bind_group: &wgpu::BindGroup,
        opaque: &[PreparedDraw],
        transparent: &[PreparedDraw],
        terrain: &[PreparedTerrain],
        grass: Option<&PreparedGrass>,
    ) {
        // Depth pass: every caster writes the nearest light-space depth.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rbx-render sun shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow.depth.view,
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
            if !terrain.is_empty() {
                pass.set_pipeline(&self.pipelines.shadow_terrain);
                for draw in terrain.iter().filter(|draw| draw.casts) {
                    pass.set_bind_group(1, &draw.bind_group, &[]);
                    set_terrain_mesh(&mut pass, draw);
                }
            }
            if let Some(grass) = grass.filter(|grass| grass.casts) {
                pass.set_pipeline(&self.pipelines.grass_shadow);
                pass.set_bind_group(1, &grass.bind_group, &[]);
                set_grass_mesh(&mut pass, grass);
            }
        }
        // Transmittance pass: no depth test, multiply every caster's
        // `1 - opacity` into a target cleared to 1.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rbx-render sun shadow transmittance"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.shadow.transmittance.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 1.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.shadow_transmit);
            pass.set_bind_group(0, shadow_bind_group, &[]);
            for draw in opaque.iter().chain(transparent).filter(|draw| draw.casts) {
                pass.set_bind_group(1, &draw.bind_group, &[]);
                pass.set_vertex_buffer(0, draw.mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(draw.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..draw.mesh.index_count, 0, 0..1);
            }
            if !terrain.is_empty() {
                pass.set_pipeline(&self.pipelines.shadow_transmit_terrain);
                for draw in terrain.iter().filter(|draw| draw.casts) {
                    pass.set_bind_group(1, &draw.bind_group, &[]);
                    set_terrain_mesh(&mut pass, draw);
                }
            }
        }
    }

    /// Renders the cloud layer and returns the bind group the scene pass
    /// composites it with.
    fn encode_clouds(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
    ) -> wgpu::BindGroup {
        let composite = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render cloud composite"),
            layout: &self.layouts.cloud_composite,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&targets.clouds.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.samplers.color),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render clouds"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.clouds.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(CLEAR_HDR),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.clouds);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(1, &self.cloud_bind_group, &[]);
        pass.draw(0..3, 0..1);
        composite
    }

    /// Renders every selected local light's shadow faces, then the horizontal
    /// and vertical EVSM moment passes for each face.
    fn encode_local_shadows(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        opaque: &[PreparedDraw],
        transparent: &[PreparedDraw],
        terrain: &[PreparedTerrain],
        grass: Option<&PreparedGrass>,
    ) {
        let plan = self.local_shadow.plan();
        for (face_index, face) in plan.faces.iter().enumerate() {
            let (Some(depth_view), Some(matrix)) = (
                self.local_shadow.depth_layer(face.layer),
                self.local_shadow.matrix_bind_group(face_index),
            ) else {
                continue;
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rbx-render local shadow"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&self.pipelines.local_shadow_depth);
                pass.set_bind_group(0, matrix, &[]);
                for draw in opaque.iter().chain(transparent).filter(|draw| draw.casts) {
                    pass.set_bind_group(1, &draw.bind_group, &[]);
                    pass.set_vertex_buffer(0, draw.mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        draw.mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(0..draw.mesh.index_count, 0, 0..1);
                }
                if !terrain.is_empty() {
                    pass.set_pipeline(&self.pipelines.local_shadow_depth_terrain);
                    for draw in terrain.iter().filter(|draw| draw.casts) {
                        pass.set_bind_group(1, &draw.bind_group, &[]);
                        set_terrain_mesh(&mut pass, draw);
                    }
                }
                if let Some(grass) = grass.filter(|grass| grass.casts) {
                    pass.set_pipeline(&self.pipelines.grass_shadow);
                    pass.set_bind_group(1, &grass.bind_group, &[]);
                    set_grass_mesh(&mut pass, grass);
                }
            }
            let (Some(intermediate), Some(horizontal)) = (
                self.local_shadow.intermediate_layer(face.layer),
                self.local_shadow.blur_bind_group(face_index, false),
            ) else {
                continue;
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rbx-render local shadow blur horizontal"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: intermediate,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_pipeline(&self.pipelines.local_shadow_blur);
                pass.set_bind_group(0, horizontal, &[]);
                pass.draw(0..3, 0..1);
            }
            let (Some(blurred), Some(vertical)) = (
                self.local_shadow.blurred_layer(face.layer),
                self.local_shadow.blur_bind_group(face_index, true),
            ) else {
                continue;
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rbx-render local shadow blur vertical"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: blurred,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_pipeline(&self.pipelines.local_shadow_blur);
                pass.set_bind_group(0, vertical, &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }

    fn encode_scene(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        opaque: &[PreparedDraw],
        transparent: &[PreparedDraw],
        terrain: &[PreparedTerrain],
        extras: SceneExtras<'_>,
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
        // Clouds are the layer at infinity: composite them over the sky
        // before any geometry, so every part and transparent surface draws
        // in front of them and nothing is occluded.
        if let Some(composite) = extras.cloud_composite {
            pass.set_pipeline(&self.pipelines.cloud_composite);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(1, composite, &[]);
            pass.draw(0..3, 0..1);
        }
        for draw in opaque {
            pass.set_pipeline(pipeline_for(&self.pipelines.scene, draw, false));
            pass.set_bind_group(1, &draw.bind_group, &[]);
            pass.set_bind_group(2, &*draw.texture, &[]);
            set_mesh(&mut pass, draw);
        }
        // Decals are overlays on their part, independent of which pass the
        // part's own surface uses. A decal with texture alpha blends in the
        // transparent phase.
        for draw in opaque.iter().chain(transparent.iter()) {
            for decal in draw.decals.iter().filter(|decal| !decal.transparent) {
                pass.set_pipeline(pipeline_for(&self.pipelines.scene, &decal.draw, false));
                pass.set_bind_group(1, &decal.draw.bind_group, &[]);
                pass.set_bind_group(2, &*decal.draw.texture, &[]);
                set_mesh(&mut pass, &decal.draw);
            }
        }
        for draw in opaque.iter().chain(transparent.iter()) {
            for decal in draw.decals.iter().filter(|decal| decal.transparent) {
                pass.set_pipeline(pipeline_for(&self.pipelines.scene, &decal.draw, true));
                pass.set_bind_group(1, &decal.draw.bind_group, &[]);
                pass.set_bind_group(2, &*decal.draw.texture, &[]);
                set_mesh(&mut pass, &decal.draw);
            }
        }
        pass.set_bind_group(2, &self.materials.terrain, &[]);
        for draw in terrain.iter().filter(|draw| !draw.water) {
            pass.set_pipeline(&self.pipelines.terrain_solid);
            pass.set_bind_group(1, &draw.bind_group, &[]);
            set_terrain_mesh(&mut pass, draw);
        }
        if let Some(grass) = extras.grass {
            pass.set_pipeline(&self.pipelines.grass);
            pass.set_bind_group(1, &grass.bind_group, &[]);
            set_grass_mesh(&mut pass, grass);
        }
        // Glass is deferred to its own pass, which reads a copy of everything
        // drawn above; see `encode_glass`.
        for draw in transparent.iter().filter(|draw| !draw.glass) {
            pass.set_pipeline(pipeline_for(&self.pipelines.scene, draw, true));
            pass.set_bind_group(1, &draw.bind_group, &[]);
            pass.set_bind_group(2, &*draw.texture, &[]);
            set_mesh(&mut pass, draw);
        }
        // The transparent loop above binds a scene material group at slot 2;
        // the water pipeline keeps the terrain layout, so restore the terrain
        // map group before drawing water after transparent geometry.
        pass.set_bind_group(2, &self.materials.terrain, &[]);
        for draw in terrain.iter().filter(|draw| draw.water) {
            pass.set_pipeline(&self.pipelines.terrain_water);
            pass.set_bind_group(1, &draw.bind_group, &[]);
            set_terrain_mesh(&mut pass, draw);
        }
    }

    /// The scene colour and depth the glass pass samples.
    fn glass_source_bind_group(
        &self,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render glass source"),
            layout: &self.layouts.glass_source,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.samplers.color),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.samplers.depth),
                },
            ],
        })
    }

    /// Draws the glass surfaces that read the resolved scene.
    ///
    /// The scene colour is copied into `targets.a` and the scene depth is
    /// bound as a texture, so the pass has no depth attachment: the shader
    /// performs the depth test and the refraction's depth rejection itself.
    /// Glass writes an opaque replacement colour, so blending order inside
    /// the pass only decides which glass layer ends up on top.
    fn encode_glass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        source: &wgpu::BindGroup,
        glass: &[PreparedDraw],
    ) {
        if !glass.iter().any(|draw| draw.glass) {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render glass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.scene.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(3, source, &[]);
        for draw in glass.iter().filter(|draw| draw.glass) {
            pass.set_pipeline(pipeline_for(&self.pipelines.scene, draw, true));
            pass.set_bind_group(1, &draw.bind_group, &[]);
            pass.set_bind_group(2, &*draw.texture, &[]);
            set_mesh(&mut pass, draw);
        }
    }

    fn encode_effects(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        uniform_bind_group: &wgpu::BindGroup,
        effects: &[PreparedEffect],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rbx-render effects"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.scene.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth.view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.effects);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(1, uniform_bind_group, &[]);
        for effect in effects {
            pass.set_bind_group(2, &effect.bind_group, &[]);
            pass.set_vertex_buffer(0, effect.vertex_buffer.slice(..));
            pass.set_index_buffer(effect.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..effect.index_count, 0, 0..1);
        }
    }

    /// Draws every enabled Highlight's fill and outline over the scene.
    ///
    /// One mask is rasterised per highlight, dilated separably to the clamped
    /// `LineThickness` radius, and composited with the fill and outline
    /// opacities. `Occluded` masks depth-test against the scene depth;
    /// `AlwaysOnTop` ignores it. The composite runs after the tonemap and
    /// writes display-referred colours straight into the display target.
    fn encode_highlights(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        snapshot: &RenderSnapshot,
        targets: &Targets,
        opaque: &[PreparedDraw],
        transparent: &[PreparedDraw],
    ) {
        if snapshot.highlights.is_empty() {
            return;
        }
        for (highlight, targets_list) in snapshot.highlights.iter().zip(&snapshot.highlight_targets)
        {
            let draws: Vec<&PreparedDraw> = opaque
                .iter()
                .chain(transparent)
                .filter(|draw| targets_list.targets.contains(&draw.id))
                .collect();
            if draws.is_empty() {
                continue;
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rbx-render highlight mask"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.highlight_mask.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.depth.view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(
                    if highlight.depth_mode == crate::scene::HighlightDepthMode::Occluded {
                        &self.pipelines.highlight_mask_occluded
                    } else {
                        &self.pipelines.highlight_mask_ontop
                    },
                );
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                for draw in &draws {
                    pass.set_bind_group(1, &draw.bind_group, &[]);
                    pass.set_vertex_buffer(0, draw.mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        draw.mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(0..draw.mesh.index_count, 0, 0..1);
                }
            }
            let texel = [
                1.0 / targets.width.max(1) as f32,
                1.0 / targets.height.max(1) as f32,
            ];
            let radius = highlight.line_thickness;
            let horizontal = HighlightDilateUniforms {
                texel: [texel[0], texel[1], 0.0, 0.0],
                params: [1.0, 0.0, radius, 0.0],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render highlight dilate horizontal",
                &self.pipelines.highlight_dilate,
                &self.layouts.highlight_dilate,
                bytes_of(&horizontal),
                &[(1, &targets.highlight_mask.view)],
                &[(2, &self.samplers.mask)],
                &targets.highlight_temp.view,
                wgpu::LoadOp::Clear(BLACK),
            );
            let vertical = HighlightDilateUniforms {
                texel: [texel[0], texel[1], 0.0, 0.0],
                params: [0.0, 1.0, radius, 0.0],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render highlight dilate vertical",
                &self.pipelines.highlight_dilate,
                &self.layouts.highlight_dilate,
                bytes_of(&vertical),
                &[(1, &targets.highlight_temp.view)],
                &[(2, &self.samplers.mask)],
                &targets.highlight_dilated.view,
                wgpu::LoadOp::Clear(BLACK),
            );
            let composite = HighlightCompositeUniforms {
                fill: [
                    highlight.fill_color.r,
                    highlight.fill_color.g,
                    highlight.fill_color.b,
                    0.0,
                ],
                outline: [
                    highlight.outline_color.r,
                    highlight.outline_color.g,
                    highlight.outline_color.b,
                    0.0,
                ],
                alpha: [
                    1.0 - highlight.fill_transparency,
                    1.0 - highlight.outline_transparency,
                    0.0,
                    0.0,
                ],
            };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render highlight composite",
                &self.pipelines.highlight_composite,
                &self.layouts.highlight_composite,
                bytes_of(&composite),
                &[
                    (1, &targets.highlight_mask.view),
                    (2, &targets.highlight_dilated.view),
                ],
                &[(3, &self.samplers.mask)],
                &targets.final_color.view,
                wgpu::LoadOp::Load,
            );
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
        clear_texture(encoder, &targets.bloom_mips[0].view, CLEAR_HDR);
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
        let full_texel = [1.0 / width.max(1) as f32, 1.0 / height.max(1) as f32];
        let mip_texel = |level: usize| {
            let level_width = (width >> (level + 1)).max(1);
            let level_height = (height >> (level + 1)).max(1);
            [1.0 / level_width as f32, 1.0 / level_height as f32]
        };
        for bloom in uniforms::bloom_effects(snapshot) {
            // Bright pass into the half-resolution scratch level.
            let bright = uniforms::bloom_bright_uniforms(bloom, full_texel);
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render bloom bright",
                &self.pipelines.bloom,
                &self.layouts.bloom,
                bytes_of(&bright),
                &[(1, color_source)],
                &[(2, &self.samplers.color)],
                &targets.bloom_scratch[0].view,
                wgpu::LoadOp::Clear(CLEAR_HDR),
            );
            // The bright half-resolution level blurs with the reference
            // kernel; the radius is `Size / 3` in full-resolution pixels, so
            // the half-resolution sigma is half of that.
            let half_sigma = bloom.sigma() * 0.5;
            let half_texel = mip_texel(0);
            for (horizontal, source, destination) in [(true, 0_usize, 1_usize), (false, 1, 0)] {
                let blur = uniforms::bloom_blur_uniforms(half_sigma, half_texel, horizontal);
                run_fullscreen(
                    encoder,
                    &self.device,
                    "rbx-render bloom blur",
                    &self.pipelines.bloom,
                    &self.layouts.bloom,
                    bytes_of(&blur),
                    &[(1, &targets.bloom_scratch[source].view)],
                    &[(2, &self.samplers.color)],
                    &targets.bloom_scratch[destination].view,
                    wgpu::LoadOp::Clear(CLEAR_HDR),
                );
            }
            // The half-resolution blurred level is the pyramid's finest
            // level; accumulate it into the result level at full weight.
            let accumulate = FullscreenUniforms { params: [0.0; 4] };
            run_fullscreen(
                encoder,
                &self.device,
                "rbx-render bloom accumulate",
                &self.pipelines.fullscreen_add,
                &self.layouts.fullscreen,
                bytes_of(&accumulate),
                &[(1, &targets.bloom_scratch[0].view)],
                &[(2, &self.samplers.color)],
                &targets.bloom_mips[0].view,
                wgpu::LoadOp::Load,
            );
            let blurred_source = &targets.bloom_scratch[0].view;
            let mut carried: &wgpu::TextureView = blurred_source;
            for (level, mip) in targets.bloom_mips.iter().enumerate().skip(1) {
                let source_texel = mip_texel(level - 1);
                let downsample = uniforms::bloom_downsample_uniforms(source_texel);
                run_fullscreen(
                    encoder,
                    &self.device,
                    "rbx-render bloom downsample",
                    &self.pipelines.bloom,
                    &self.layouts.bloom,
                    bytes_of(&downsample),
                    &[(1, carried)],
                    &[(2, &self.samplers.color)],
                    &mip.view,
                    wgpu::LoadOp::Clear(CLEAR_HDR),
                );
                carried = &mip.view;
            }
            // Tent upsample accumulates the coarse levels into the finer ones
            // and finally into level 0, which the tonemap reads.
            for level in (0..crate::gpu::targets::BLOOM_MIP_COUNT - 1).rev() {
                let upsample = uniforms::bloom_upsample_uniforms(mip_texel(level), 0.5);
                run_fullscreen(
                    encoder,
                    &self.device,
                    "rbx-render bloom upsample",
                    &self.pipelines.bloom,
                    &self.layouts.bloom,
                    bytes_of(&upsample),
                    &[(1, &targets.bloom_mips[level + 1].view)],
                    &[(2, &self.samplers.color)],
                    &targets.bloom_mips[level].view,
                    wgpu::LoadOp::Load,
                );
            }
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
                (2, &targets.bloom_mips[0].view),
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

#[allow(clippy::too_many_arguments)]
fn create_frame_bind_group(
    device: &wgpu::Device,
    layouts: &PassLayouts,
    frame_buffer: &wgpu::Buffer,
    light_buffer: &wgpu::Buffer,
    shadow_view: &wgpu::TextureView,
    depth_sampler: &wgpu::Sampler,
    transmittance_view: &wgpu::TextureView,
    color_sampler: &wgpu::Sampler,
    sky: &SkyTextures,
    materials: &MaterialImages,
    material_sampler: &wgpu::Sampler,
    ambient_occlusion: &wgpu::TextureView,
    local_shadow_uniforms: &wgpu::Buffer,
    local_shadow_moments: &wgpu::TextureView,
    volumes: &Volumes,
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
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(transmittance_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(color_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(sky.cube()),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::Sampler(color_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(sky.sun()),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(sky.moon()),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(materials.diffuse.view()),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(materials.normal.view()),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(materials.specular.view()),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::Sampler(material_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(ambient_occlusion),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: wgpu::BindingResource::Sampler(color_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 16,
                resource: local_shadow_uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 17,
                resource: wgpu::BindingResource::TextureView(local_shadow_moments),
            },
            wgpu::BindGroupEntry {
                binding: 18,
                resource: wgpu::BindingResource::Sampler(color_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 19,
                resource: volumes.clusters.ranges.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 20,
                resource: volumes.clusters.indices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 21,
                resource: wgpu::BindingResource::TextureView(volumes.light_grid.view()),
            },
            wgpu::BindGroupEntry {
                binding: 22,
                resource: wgpu::BindingResource::Sampler(color_sampler),
            },
        ],
    })
}

fn create_terrain_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    side: &wgpu::TextureView,
    bottom: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rbx-render terrain detail"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(side),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(bottom),
            },
        ],
    })
}

fn pipeline_for<'a>(
    scene: &'a ScenePipelines,
    draw: &PreparedDraw,
    transparent: bool,
) -> &'a wgpu::RenderPipeline {
    if draw.glass {
        return if draw.double_sided {
            &scene.glass_double
        } else {
            &scene.glass
        };
    }
    if transparent {
        match (draw.forcefield, draw.double_sided) {
            (true, true) => &scene.forcefield_double,
            (true, false) => &scene.forcefield,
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

fn set_grass_mesh(pass: &mut wgpu::RenderPass<'_>, grass: &PreparedGrass) {
    pass.set_vertex_buffer(0, grass.mesh.vertex_buffer.slice(..));
    pass.set_index_buffer(grass.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..grass.mesh.index_count, 0, 0..1);
}

fn set_terrain_mesh(pass: &mut wgpu::RenderPass<'_>, draw: &PreparedTerrain) {
    pass.set_vertex_buffer(0, draw.mesh.vertex_buffer.slice(..));
    pass.set_index_buffer(draw.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..draw.mesh.index_count, 0, 0..1);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_fullscreen(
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
    use super::{CLEAR_HDR, GpuRenderer};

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
            "effects",
            "shadow",
            "sky",
            "blur",
            "bloom",
            "fullscreen",
            "sun_rays",
            "tonemap",
            "ssao_prepass",
            "ssao_depth",
            "ssao_mip",
            "ssao_occlusion",
            "ssao_blur",
            "ssao_composite",
        ] {
            let def = super::super::shaders::shader(name);
            assert_eq!(def.name, name);
        }
    }

    #[test]
    fn clear_hdr_is_transparent_black() {
        assert_eq!(CLEAR_HDR.a, 0.0);
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_3d_and_overlay_to_rgba() {
        use rbx_math::{Color3, ColorSequence, NumberSequence, Rect, Vector2, Vector3};

        use crate::gpu::{
            ImageHandle, OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayFrame,
            OverlayGradient, OverlayGradientKind, OverlayGradientPaint, OverlayImage,
            OverlayRotatedRect, OverlaySubmission, OverlayText, OverlayTextRun, OverlayTextStyle,
            OverlayTileMode, open_default_device,
        };
        use crate::text::{
            FontFace, FontSizeKey, GlyphAtlas, GlyphCache, GlyphProvider, RasterGlyph, TextError,
        };
        use crate::{
            Camera, FrameInput, Geometry, Lighting, PartShape, QualityLevel, RenderId, Scene,
            ScenePart, Technology,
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
                    advance: 10.0,
                    coverage: vec![255; 48],
                }))
            }
        }

        const WIDTH: u32 = 96;
        const HEIGHT: u32 = 96;
        let _guard = crate::gpu::test_guard();
        let Ok((device, queue)) = open_default_device(&crate::gpu::GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored 3D + overlay test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: rbx_math::CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(WIDTH as f32, HEIGHT as f32))
        };
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Cube".to_owned(),
            cframe: rbx_math::CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(2.0, 2.0, 2.0),
            },
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![part],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::ShadowMap,
                ..Lighting::default()
            },
            quality: QualityLevel(14),
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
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
        let gradient_rect = Rect::from_corners(4.0, 4.0, 44.0, 44.0);
        let image_rect = Rect::from_corners(4.0, 60.0, 24.0, 80.0);
        let style = OverlayTextStyle {
            size: Some(20.0),
            color: Some(Color3::new(1.0, 1.0, 1.0)),
            transparency: Some(0.0),
            ..Default::default()
        };
        let list = OverlayDrawList {
            commands: vec![
                OverlayCommand::Gradient(OverlayGradient {
                    rect: OverlayRotatedRect::axis_aligned(gradient_rect),
                    corner: OverlayCornerRadii::uniform(6.0),
                    paint,
                    z_index: 0,
                }),
                OverlayCommand::Text(OverlayText {
                    runs: vec![OverlayTextRun {
                        text: "A".to_owned(),
                        style,
                        position: Vector2::new(50.0, 8.0),
                        width: 10.0,
                    }],
                    gradient: None,
                    stroke: None,
                    rotation: 0.0,
                    pivot: Vector2::ZERO,
                    clip: OverlayRotatedRect::axis_aligned(Rect::from_corners(
                        0.0, 0.0, 100.0, 100.0,
                    )),
                    corner: OverlayCornerRadii::default(),
                    z_index: 1,
                }),
                OverlayCommand::Image(OverlayImage {
                    rect: OverlayRotatedRect::axis_aligned(image_rect),
                    clip: OverlayRotatedRect::axis_aligned(image_rect),
                    source: Rect::from_corners(0.0, 0.0, 2.0, 2.0),
                    texture_size: Vector2::new(2.0, 2.0),
                    texture: ImageHandle(7),
                    color: Color3::new(1.0, 1.0, 1.0),
                    transparency: 0.0,
                    corner: OverlayCornerRadii::default(),
                    resample: crate::gpu::overlay::OverlayResample::Default,
                    gradient: None,
                    z_index: 2,
                }),
            ],
            clips: Vec::new(),
        };
        let mut glyphs = GlyphCache::new(
            Box::new(BlockGlyphs),
            GlyphAtlas::new(64, 64, 1).expect("atlas is valid"),
        );
        let mut overlay = OverlayFrame::new();
        overlay
            .prepare(
                &list,
                &mut glyphs,
                Vector2::new(WIDTH as f32, HEIGHT as f32),
            )
            .expect("overlay frame prepares");
        renderer
            .upload_overlay_image(
                ImageHandle(7),
                2,
                2,
                &[
                    0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255,
                ],
            )
            .expect("image uploads");
        let pixels = renderer
            .render_to_rgba_with_overlay(
                &snapshot,
                WIDTH,
                HEIGHT,
                Some(OverlaySubmission {
                    frame: &overlay,
                    glyphs: &glyphs,
                }),
            )
            .expect("3D + overlay render succeeds");
        assert_eq!(pixels.len(), (WIDTH * HEIGHT * 4) as usize);
        let pixel = |x: u32, y: u32| {
            let index = ((y * WIDTH + x) * 4) as usize;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let luminance = |x: u32, y: u32| {
            let value = pixel(x, y);
            0.2126 * f32::from(value[0]) / 255.0
                + 0.7152 * f32::from(value[1]) / 255.0
                + 0.0722 * f32::from(value[2]) / 255.0
        };
        assert_eq!(
            pixel(90, 90)[3],
            255,
            "the display pass writes opaque alpha"
        );
        let center = luminance(48, 48);
        let sky = luminance(90, 90);
        assert!(center > 0.05, "the lit cube is not black: {center}");
        assert!(
            (center - sky).abs() > 0.01,
            "the cube differs from the sky background"
        );
        let left = pixel(12, 24);
        assert!(
            left[0] > left[2] + 40,
            "overlay gradient left side is not red: {left:?}"
        );
        let right = pixel(36, 24);
        assert!(
            right[2] > right[0] + 40,
            "overlay gradient right side is not blue: {right:?}"
        );
        let text = pixel(52, 20);
        assert!(
            text[0] > 200 && text[1] > 200 && text[2] > 200,
            "overlay glyph is not white: {text:?}"
        );
        let image = pixel(12, 70);
        assert!(
            image[1] > 200 && image[0] < 50 && image[2] < 50,
            "uploaded image is not green: {image:?}"
        );
    }
}
