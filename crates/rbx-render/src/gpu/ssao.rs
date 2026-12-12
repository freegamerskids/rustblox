//! The screen-space ambient-occlusion chain.
//!
//! Reference pass structure: `SSAOVS`/`SSAOFS`, `SSAODepthDownFS`,
//! `SSAOBlurXFS`, `SSAOBlurYFS` and `SSAOCompositVS`/`SSAOCompositFS` from
//! the pinned client's shader pack. The behaviour this module reproduces is
//! recorded in `docs/spec/render.md` §2.17; the WGSL under `shaders/ssao_*`
//! is authored from that description.
//!
//! One frame runs, in order:
//!
//! 1. a depth prepass of the visible opaque geometry (the reference's
//!    geometry depth map),
//! 2. a half-resolution minimum-depth downsample and a three-level minimum
//!    pyramid (the reference's `SSAODepthDownFS` and the mip levels `SSAOFS`
//!    reads with `textureLod`),
//! 3. the occlusion pass, storing `(occlusion, depth)`,
//! 4. a separable seven-tap, depth-aware blur, and
//! 5. a full-resolution five-tap composite that resolves depth edges.
//!
//! The result is a full-resolution `R8Unorm` openness map: `1` is fully
//! open, `0` fully occluded. The scene and terrain shaders multiply their
//! ambient term by it; direct light is untouched, matching the reference's
//! ambient-only occlusion and `docs/spec/rendering.md` §3.8.2.

use bytemuck::{Pod, Zeroable};

use super::mesh_cache::GpuMesh;
use super::pipelines::{DEPTH_FORMAT, HIGHLIGHT_FORMAT, PassLayouts, SsaoPipelines};
use super::renderer::run_fullscreen;
use super::targets::{Samplers, TextureWithView};
use crate::scene::RenderSnapshot;

/// The half-resolution occlusion and blur target format.
pub(crate) const SSAO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// The reference's normalised linear depth scale: `view_depth / 500`.
const DEPTH_SCALE: f32 = 0.002;
/// The deepest geometry value; anything past it is treated as sky.
const MAX_DEPTH: f32 = 0.998;
/// Kernel radius bounds in texels, from `SSAOFS`.
const MIN_RADIUS_TEXELS: f32 = 10.0;
const MAX_RADIUS_TEXELS: f32 = 100.0;
/// How strongly one ring's pair-mean occlusion attenuates the ambient.
///
/// One occluded direction of eight removes `STRENGTH / 8` of the openness, so
/// the default reaches full occlusion only when most rings are blocked.
const OCCLUSION_STRENGTH: f32 = 2.0;
/// The composite's neighbour depth match and centre disagreement, in the
/// same normalised units (`0.0008` and `0.00004` in the reference).
const COMPOSITE_MATCH: f32 = 0.0008;
const COMPOSITE_DISAGREE: f32 = 0.00004;
/// The reference's mip count for the depth pyramid (levels 0..=2).
const PYRAMID_LEVELS: u32 = 3;

/// Uniform block for the depth downsample and pyramid passes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct SsaoDepthUniforms {
    /// xy: `1 / full_resolution`; z, w unused.
    params: [f32; 4],
    /// x: near plane, y: far plane, z: depth scale, w: deepest geometry.
    depth: [f32; 4],
}

/// Uniform block for the occlusion pass.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct SsaoOcclusionUniforms {
    /// xy: UV radius per unit normalised depth; zw: orthographic UV radius.
    radius: [f32; 4],
    /// x: perspective flag, y: min radius texels, z: max radius texels,
    /// w: maximum mip level.
    params: [f32; 4],
    /// xy: `1 / half_resolution`.
    texel: [f32; 4],
    /// x: direction count, y: occlusion strength.
    kernel: [f32; 4],
}

/// Uniform block for one blur direction.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct SsaoBlurUniforms {
    /// xy: one-texel step along the blur axis.
    params: [f32; 4],
}

/// Uniform block for the full-resolution composite.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct SsaoCompositeUniforms {
    /// xy: `1 / half_resolution`, z: match tolerance, w: disagreement.
    params: [f32; 4],
    /// x: near plane, y: far plane, z: depth scale, w: deepest geometry.
    depth: [f32; 4],
}

/// The per-frame uniform values of every SSAO pass.
#[derive(Debug, Clone, Copy, Default)]
struct SsaoFrameUniforms {
    depth: SsaoDepthUniforms,
    occlusion: SsaoOcclusionUniforms,
    blur_x: SsaoBlurUniforms,
    blur_y: SsaoBlurUniforms,
    composite: SsaoCompositeUniforms,
}

/// One size's SSAO intermediates.
#[derive(Debug)]
struct SsaoTargets {
    width: u32,
    height: u32,
    half_width: u32,
    half_height: u32,
    mip_levels: u32,
    /// Full-resolution visible depth written by the prepass.
    depth: TextureWithView,
    /// Half-resolution minimum-depth pyramid; level 0 is the downsample.
    _pyramid: wgpu::Texture,
    /// All pyramid levels, for the occlusion pass's `textureLod`.
    pyramid_sampled: wgpu::TextureView,
    /// One single-level view per pyramid level, as render targets.
    pyramid_levels: Vec<wgpu::TextureView>,
    /// Half-resolution `(occlusion, depth)` written by the occlusion pass.
    occlusion: TextureWithView,
    blur_a: TextureWithView,
    /// Half-resolution `(occlusion, depth)` after both blur directions.
    blurred: TextureWithView,
    /// Full-resolution openness read by the scene and terrain shaders.
    composite: TextureWithView,
}

impl SsaoTargets {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let half_width = width.div_ceil(2);
        let half_height = height.div_ceil(2);
        let mip_levels = PYRAMID_LEVELS.min(1 + half_width.min(half_height).max(1).ilog2());
        let depth = texture(
            device,
            "rbx-render ssao depth",
            width,
            height,
            1,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let pyramid = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render ssao depth pyramid"),
            size: wgpu::Extent3d {
                width: half_width,
                height: half_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let pyramid_sampled = pyramid.create_view(&wgpu::TextureViewDescriptor::default());
        let pyramid_levels = (0..mip_levels)
            .map(|level| {
                pyramid.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("rbx-render ssao depth level"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let half = |label: &str, format| {
            texture(
                device,
                label,
                half_width,
                half_height,
                1,
                format,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        };
        Self {
            width,
            height,
            half_width,
            half_height,
            mip_levels,
            depth,
            _pyramid: pyramid,
            pyramid_sampled,
            pyramid_levels,
            occlusion: half("rbx-render ssao occlusion", SSAO_FORMAT),
            blur_a: half("rbx-render ssao blur a", SSAO_FORMAT),
            blurred: half("rbx-render ssao blur b", SSAO_FORMAT),
            composite: texture(
                device,
                "rbx-render ssao composite",
                width,
                height,
                1,
                HIGHLIGHT_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            ),
        }
    }
}

/// A texture and its default view.
fn texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    mip_level_count: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> TextureWithView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    TextureWithView { texture, view }
}

/// The chain's targets, uniforms and white fallback.
#[derive(Debug)]
pub(crate) struct SsaoChain {
    enabled: bool,
    generation: u64,
    white: TextureWithView,
    targets: Option<SsaoTargets>,
    uniforms: SsaoFrameUniforms,
}

impl SsaoChain {
    /// Creates the chain and its all-open fallback texture.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let white = texture(
            device,
            "rbx-render ssao open",
            1,
            1,
            1,
            HIGHLIGHT_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &white.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255_u8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(1),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        Self {
            enabled: false,
            generation: 0,
            white,
            targets: None,
            uniforms: SsaoFrameUniforms::default(),
        }
    }

    /// The identity of the view [`Self::output_view`] currently returns.
    ///
    /// The frame bind group is rebuilt whenever this changes.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// The openness map the scene and terrain shaders sample.
    ///
    /// Disabled frames get a 1×1 all-white texture, so the shader's ambient
    /// multiply is exactly `ambient * 1.0` and the previous image is
    /// reproduced bit for bit.
    pub(crate) fn output_view(&self) -> &wgpu::TextureView {
        match self.targets.as_ref() {
            Some(targets) if self.enabled => &targets.composite.view,
            _ => &self.white.view,
        }
    }

    /// Whether [`Self::encode`] has work to do this frame.
    pub(crate) fn is_active(&self) -> bool {
        self.enabled && self.targets.is_some()
    }

    /// The full-resolution composite texture, for the acceptance test.
    #[cfg(test)]
    pub(crate) fn composite_texture(&self) -> Option<&wgpu::Texture> {
        self.targets
            .as_ref()
            .filter(|_| self.enabled)
            .map(|targets| &targets.composite.texture)
    }

    /// Enables the chain, sizes its targets and uploads the frame uniforms.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        snapshot: &RenderSnapshot,
        width: u32,
        height: u32,
    ) {
        let settings = snapshot.quality.ambient_occlusion.clamped();
        let enabled = settings.enabled && snapshot.lighting.ambient_occlusion_intensity > 0.0;
        if !enabled {
            if self.enabled {
                self.enabled = false;
                self.generation = self.generation.wrapping_add(1);
            }
            return;
        }
        let stale = self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.width != width.max(1) || targets.height != height.max(1));
        if stale {
            self.targets = Some(SsaoTargets::new(device, width, height));
        }
        if stale || !self.enabled {
            self.enabled = true;
            self.generation = self.generation.wrapping_add(1);
        }
        if let Some(targets) = self.targets.as_ref() {
            self.uniforms = SsaoFrameUniforms::new(snapshot, targets, settings);
        }
    }

    /// Encodes the prepass and the full SSAO chain.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &SsaoPipelines,
        layouts: &PassLayouts,
        samplers: &Samplers,
        frame_bind_group: &wgpu::BindGroup,
        draws: &[(&GpuMesh, &wgpu::BindGroup)],
        terrain: &[(&GpuMesh, &wgpu::BindGroup)],
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        if !self.enabled {
            return;
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rbx-render ssao prepass"),
                color_attachments: &[],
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
            pass.set_bind_group(0, frame_bind_group, &[]);
            pass.set_pipeline(&pipelines.prepass);
            for (mesh, bind_group) in draws {
                pass.set_bind_group(1, *bind_group, &[]);
                set_mesh(&mut pass, mesh);
            }
            if !terrain.is_empty() {
                pass.set_pipeline(&pipelines.prepass_terrain);
                for (mesh, bind_group) in terrain {
                    pass.set_bind_group(1, *bind_group, &[]);
                    set_mesh(&mut pass, mesh);
                }
            }
        }
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        run_fullscreen(
            encoder,
            device,
            "rbx-render ssao depth down",
            &pipelines.depth_down,
            &layouts.ssao_depth,
            bytemuck::bytes_of(&self.uniforms.depth),
            &[(1, &targets.depth.view)],
            &[(2, &samplers.depth)],
            &targets.pyramid_levels[0],
            clear,
        );
        for level in 1..targets.mip_levels {
            run_fullscreen(
                encoder,
                device,
                "rbx-render ssao depth mip",
                &pipelines.depth_mip,
                &layouts.ssao_mip,
                bytemuck::bytes_of(&SsaoBlurUniforms::default()),
                &[(1, &targets.pyramid_levels[level as usize - 1])],
                &[(2, &samplers.depth)],
                &targets.pyramid_levels[level as usize],
                clear,
            );
        }
        run_fullscreen(
            encoder,
            device,
            "rbx-render ssao occlusion",
            &pipelines.occlusion,
            &layouts.ssao_occlusion,
            bytemuck::bytes_of(&self.uniforms.occlusion),
            &[(1, &targets.pyramid_sampled)],
            &[(2, &samplers.depth)],
            &targets.occlusion.view,
            clear,
        );
        run_fullscreen(
            encoder,
            device,
            "rbx-render ssao blur horizontal",
            &pipelines.blur,
            &layouts.ssao_blur,
            bytemuck::bytes_of(&self.uniforms.blur_x),
            &[(1, &targets.occlusion.view)],
            &[(2, &samplers.color)],
            &targets.blur_a.view,
            clear,
        );
        run_fullscreen(
            encoder,
            device,
            "rbx-render ssao blur vertical",
            &pipelines.blur,
            &layouts.ssao_blur,
            bytemuck::bytes_of(&self.uniforms.blur_y),
            &[(1, &targets.blur_a.view)],
            &[(2, &samplers.color)],
            &targets.blurred.view,
            clear,
        );
        run_fullscreen(
            encoder,
            device,
            "rbx-render ssao composite",
            &pipelines.composite,
            &layouts.ssao_composite,
            bytemuck::bytes_of(&self.uniforms.composite),
            &[(1, &targets.blurred.view), (3, &targets.depth.view)],
            &[(2, &samplers.color), (4, &samplers.depth)],
            &targets.composite.view,
            clear,
        );
    }
}

impl SsaoFrameUniforms {
    fn new(
        snapshot: &RenderSnapshot,
        targets: &SsaoTargets,
        settings: crate::quality::AmbientOcclusion,
    ) -> Self {
        let near = (-snapshot.camera.near_plane_z).max(0.001);
        let far = super::math::FAR_PLANE;
        let projection = snapshot.projection;
        let radius = settings.radius_studs;
        // The reference projects `0.004 / depth` in its 1/500-stud depth
        // units, i.e. `2 / view_depth` screen fractions. Solve for the world
        // radius instead so the kernel stays round in studs.
        let (radius_x, radius_y) = if projection.perspective {
            let tan_h = (projection.tan_h as f32).max(1.0e-6);
            let tan_v = (projection.tan_v as f32).max(1.0e-6);
            (
                radius / (2.0 * tan_h * 500.0),
                radius / (2.0 * tan_v * 500.0),
            )
        } else {
            (
                radius / (2.0 * (projection.half_w as f32).max(1.0e-6)),
                radius / (2.0 * (projection.half_h as f32).max(1.0e-6)),
            )
        };
        let texel_x = 1.0 / targets.half_width as f32;
        let texel_y = 1.0 / targets.half_height as f32;
        let depth = [near, far, DEPTH_SCALE, MAX_DEPTH];
        Self {
            depth: SsaoDepthUniforms {
                params: [
                    1.0 / targets.width as f32,
                    1.0 / targets.height as f32,
                    0.0,
                    0.0,
                ],
                depth,
            },
            occlusion: SsaoOcclusionUniforms {
                radius: [
                    if projection.perspective {
                        radius_x
                    } else {
                        0.0
                    },
                    if projection.perspective {
                        radius_y
                    } else {
                        0.0
                    },
                    if projection.perspective {
                        0.0
                    } else {
                        radius_x
                    },
                    if projection.perspective {
                        0.0
                    } else {
                        radius_y
                    },
                ],
                params: [
                    if projection.perspective { 1.0 } else { 0.0 },
                    MIN_RADIUS_TEXELS,
                    MAX_RADIUS_TEXELS,
                    (targets.mip_levels.saturating_sub(1)) as f32,
                ],
                texel: [texel_x, texel_y, 0.0, 0.0],
                kernel: [settings.directions as f32, OCCLUSION_STRENGTH, 0.0, 0.0],
            },
            blur_x: SsaoBlurUniforms {
                params: [texel_x, 0.0, 0.0, 0.0],
            },
            blur_y: SsaoBlurUniforms {
                params: [0.0, texel_y, 0.0, 0.0],
            },
            composite: SsaoCompositeUniforms {
                params: [texel_x, texel_y, COMPOSITE_MATCH, COMPOSITE_DISAGREE],
                depth,
            },
        }
    }
}

fn set_mesh(pass: &mut wgpu::RenderPass<'_>, mesh: &GpuMesh) {
    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
}

#[cfg(test)]
mod tests {
    use rbx_math::{CFrame, Color3, Vector2, Vector3};

    use super::{
        SsaoBlurUniforms, SsaoCompositeUniforms, SsaoDepthUniforms, SsaoOcclusionUniforms,
    };
    use crate::gpu::GpuRenderer;
    use crate::{
        Camera, FrameInput, Geometry, Lighting, PartShape, QualityLevel, RenderId, Scene,
        ScenePart, Technology,
    };

    #[test]
    fn uniforms_match_their_wgsl_layouts() {
        assert_eq!(std::mem::size_of::<SsaoDepthUniforms>(), 32);
        assert_eq!(std::mem::size_of::<SsaoOcclusionUniforms>(), 64);
        assert_eq!(std::mem::size_of::<SsaoBlurUniforms>(), 16);
        assert_eq!(std::mem::size_of::<SsaoCompositeUniforms>(), 32);
    }

    /// The acceptance scene: a floor block with two boxes standing on it,
    /// ambient-lit only (`Brightness = 0`) so screen-space occlusion is the
    /// only thing that can darken the surfaces.
    fn acceptance_input(width: u32, height: u32) -> FrameInput {
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(10.0, 8.0, 14.0), Vector3::new(0.0, 1.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let floor = ScenePart {
            id: RenderId(1),
            path: "Workspace.Floor".to_owned(),
            cframe: CFrame::new(0.0, -0.5, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(40.0, 1.0, 40.0),
            },
            ..ScenePart::default()
        };
        let first = ScenePart {
            id: RenderId(2),
            path: "Workspace.First".to_owned(),
            cframe: CFrame::new(-3.0, 1.0, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(4.0, 4.0, 4.0),
            },
            ..ScenePart::default()
        };
        let second = ScenePart {
            id: RenderId(3),
            path: "Workspace.Second".to_owned(),
            cframe: CFrame::new(3.0, 1.5, 1.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(3.0, 5.0, 3.0),
            },
            ..ScenePart::default()
        };
        FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![floor, first, second],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::Future,
                brightness: 0.0,
                outdoor_ambient: Color3::new(0.5, 0.5, 0.5),
                ..Lighting::default()
            },
            quality: QualityLevel(21),
            ..FrameInput::default()
        }
    }

    fn luminance(pixels: &[u8], width: usize, x: usize, y: usize) -> f64 {
        let index = (y * width + x) * 4;
        let pixel = &pixels[index..index + 3];
        f64::from(pixel[0]) * 0.2126 + f64::from(pixel[1]) * 0.7152 + f64::from(pixel[2]) * 0.0722
    }

    fn window_mean(
        pixels: &[u8],
        width: usize,
        height: usize,
        x: f32,
        y: f32,
        radius: usize,
    ) -> f64 {
        let centre_x = x.round().clamp(0.0, (width - 1) as f32) as usize;
        let centre_y = y.round().clamp(0.0, (height - 1) as f32) as usize;
        let mut total = 0.0;
        let mut count = 0;
        for dy in 0..=radius * 2 {
            for dx in 0..=radius * 2 {
                let px = (centre_x + dx).saturating_sub(radius).min(width - 1);
                let py = (centre_y + dy).saturating_sub(radius).min(height - 1);
                total += luminance(pixels, width, px, py);
                count += 1;
            }
        }
        total / f64::from(count)
    }

    fn fnv(pixels: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in pixels {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }

    fn read_ao(renderer: &GpuRenderer, width: u32, height: u32) -> Vec<u8> {
        let texture = renderer.ssao_texture().expect("composite texture");
        let padded = (width as usize).div_ceil(256) * 256;
        let buffer = renderer.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssao debug readback"),
            size: (padded * height as usize) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder =
            renderer
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("ssao debug readback"),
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
        renderer.queue().submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        receiver.recv().expect("map callback").expect("mapped");
        let mapped = slice.get_mapped_range().expect("map range");
        let mut pixels = vec![0_u8; width as usize * height as usize];
        for row in 0..height as usize {
            let start = row * padded;
            pixels[row * width as usize..][..width as usize]
                .copy_from_slice(&mapped[start..start + width as usize]);
        }
        drop(mapped);
        buffer.unmap();
        pixels
    }

    fn encode_png(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer.write_image_data(pixels).expect("png data");
        }
        bytes
    }

    /// Renders the acceptance scene with SSAO on and off.
    ///
    /// The reference chain darkens the floor at contact with both boxes and
    /// leaves the flat floor away from them and the camera-facing box faces
    /// unchanged. With the chain disabled the renderer must reproduce the
    /// image produced with the chain disabled bit for bit; `BASELINE_640` is
    /// the FNV-1a hash recorded on the renderer at the commit that landed the
    /// material detiling of `docs/spec/render.md` section 2.19, i.e. the last
    /// image before this chain (determinism is per adapter, as with the other
    /// ignored GPU tests). Re-record it only when a change legitimately alters
    /// the scene outside the AO path.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn ssao_darkens_contacts_and_disabled_is_bit_identical() {
        const BASELINE_640: u64 = 0x2455_cbe1_9425_ad74;
        let _guard = crate::gpu::test_guard();
        let Ok((device, queue)) =
            crate::gpu::open_default_device(&crate::gpu::GpuOptions::default())
        else {
            eprintln!("no GPU adapter available; skipping the ignored SSAO test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let (width, height) = (640_u32, 360_u32);
        let input = acceptance_input(width, height);
        let camera = input.camera.expect("acceptance scene has a camera");
        let mut snapshot = input.build().expect("camera present");
        assert!(snapshot.quality.ambient_occlusion.enabled);
        let enabled = renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("SSAO render succeeds");
        let ao = read_ao(&renderer, width, height);
        let ao_rgba: Vec<u8> = ao
            .iter()
            .flat_map(|value| [*value, *value, *value, 255])
            .collect();
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/ssao");
        std::fs::create_dir_all(&directory).expect("artifact directory");
        std::fs::write(
            directory.join("ao_640x360.png"),
            encode_png(&ao_rgba, width, height),
        )
        .expect("ao capture");
        snapshot.quality.ambient_occlusion.enabled = false;
        let disabled = renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("disabled render succeeds");
        assert_eq!(
            fnv(&disabled),
            BASELINE_640,
            "the SSAO-disabled frame must reproduce the pre-SSAO image"
        );
        assert_ne!(fnv(&enabled), fnv(&disabled), "SSAO must change the image");

        // World-space sample points. The floor's top is y = 0.
        let contact = camera.world_to_viewport_point(Vector3::new(-1.1, 0.002, 2.1));
        let corner = camera.world_to_viewport_point(Vector3::new(0.25, 0.002, 1.6));
        let far_floor = camera.world_to_viewport_point(Vector3::new(9.0, 0.002, -9.0));
        let box_face = camera.world_to_viewport_point(Vector3::new(-3.0, 2.0, 2.05));
        let ao_at = |point: crate::ProjectedPoint| {
            let x = point.x.round().clamp(0.0, (width - 1) as f32) as usize;
            let y = point.y.round().clamp(0.0, (height - 1) as f32) as usize;
            ao[y * width as usize + x]
        };
        println!(
            "openness contact {} corner {} far {} face {}",
            ao_at(contact),
            ao_at(corner),
            ao_at(far_floor),
            ao_at(box_face)
        );
        let contact_before = window_mean(
            &disabled,
            width as usize,
            height as usize,
            contact.x,
            contact.y,
            3,
        );
        let contact_after = window_mean(
            &enabled,
            width as usize,
            height as usize,
            contact.x,
            contact.y,
            3,
        );
        let corner_before = window_mean(
            &disabled,
            width as usize,
            height as usize,
            corner.x,
            corner.y,
            3,
        );
        let corner_after = window_mean(
            &enabled,
            width as usize,
            height as usize,
            corner.x,
            corner.y,
            3,
        );
        let far_before = window_mean(
            &disabled,
            width as usize,
            height as usize,
            far_floor.x,
            far_floor.y,
            4,
        );
        let far_after = window_mean(
            &enabled,
            width as usize,
            height as usize,
            far_floor.x,
            far_floor.y,
            4,
        );
        let face_before = window_mean(
            &disabled,
            width as usize,
            height as usize,
            box_face.x,
            box_face.y,
            3,
        );
        let face_after = window_mean(
            &enabled,
            width as usize,
            height as usize,
            box_face.x,
            box_face.y,
            3,
        );

        let darkened = (0..width as usize * height as usize)
            .filter(|index| {
                luminance(
                    &enabled,
                    width as usize,
                    index % width as usize,
                    index / width as usize,
                ) + 1.5
                    < luminance(
                        &disabled,
                        width as usize,
                        index % width as usize,
                        index / width as usize,
                    )
            })
            .count();

        // Artifacts for the acceptance note and the spec comparison.
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/ssao");
        std::fs::create_dir_all(&dir).expect("artifact directory");
        std::fs::write(
            dir.join("after_640x360.png"),
            encode_png(&enabled, width, height),
        )
        .expect("after capture");
        std::fs::write(
            dir.join("before_640x360.png"),
            encode_png(&disabled, width, height),
        )
        .expect("before capture");
        std::fs::write(
            dir.join("ao_640x360.png"),
            encode_png(&ao_rgba, width, height),
        )
        .expect("ao capture");

        // The acceptance captures: the same scene at 1280x720. The disabled
        // frame again reproduces the pre-SSAO image bit for bit.
        let (large_width, large_height) = (1280_u32, 720_u32);
        let input = acceptance_input(large_width, large_height);
        let mut large = input.build().expect("camera present");
        let large_enabled = renderer
            .render_to_rgba(&large, large_width, large_height)
            .expect("large SSAO render succeeds");
        large.quality.ambient_occlusion.enabled = false;
        let large_disabled = renderer
            .render_to_rgba(&large, large_width, large_height)
            .expect("large disabled render succeeds");
        assert_eq!(
            fnv(&large_disabled),
            0x4fff_498b_2f9c_8907,
            "the SSAO-disabled 1280x720 frame must reproduce the pre-SSAO image"
        );
        std::fs::create_dir_all(&dir).expect("artifact directory");
        std::fs::write(
            dir.join("after_1280x720.png"),
            encode_png(&large_enabled, large_width, large_height),
        )
        .expect("large after capture");
        std::fs::write(
            dir.join("before_1280x720.png"),
            encode_png(&large_disabled, large_width, large_height),
        )
        .expect("large before capture");

        println!(
            "contact {:.2} -> {:.2} ({:?}..{:?}), corner {:.2} -> {:.2}, far floor {:.2} -> {:.2}, box face {:.2} -> {:.2}, darkened pixels {darkened}",
            contact_before,
            contact_after,
            contact.x,
            contact.y,
            corner_before,
            corner_after,
            far_before,
            far_after,
            face_before,
            face_after
        );
        assert!(
            contact_before - contact_after > 4.0,
            "the floor must darken at the box contact: {contact_before} -> {contact_after}"
        );
        assert!(
            corner_before - corner_after > 4.0,
            "the floor between the boxes must darken in the concave corner: {corner_before} -> {corner_after}"
        );
        assert!(
            darkened > 500,
            "the occlusion must cover a contact band, not one pixel: {darkened}"
        );
        assert!(
            (far_before - far_after).abs() < 1.5,
            "the flat floor away from the boxes must stay unoccluded: {far_before} -> {far_after}"
        );
        assert!(
            (face_before - face_after).abs() < 1.5,
            "a camera-facing box face must stay unoccluded: {face_before} -> {face_after}"
        );
    }
}
