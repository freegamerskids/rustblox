//! Render pipelines and their bind-group layouts.

use std::collections::HashMap;

use wgpu::{
    BindGroupLayout, BlendComponent, BlendFactor, BlendOperation, BlendState, ColorTargetState,
    ColorWrites, CompareFunction, DepthBiasState, DepthStencilState, FragmentState,
    MultisampleState, PipelineLayout, PrimitiveState, RenderPipeline, RenderPipelineDescriptor,
    ShaderModule, StencilState, TextureFormat, VertexBufferLayout, VertexState,
};

use super::mesh_cache::{
    effect_vertex_layout, grass_vertex_layout, terrain_vertex_layout, vertex_layout,
};
use super::shaders;

/// The HDR scene and post-effect format.
pub(crate) const HDR_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// The scene depth format.
pub(crate) const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
/// The offscreen display format.
pub(crate) const FINAL_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
/// The single-channel mask format used by highlights and the shadow
/// transmittance map.
pub(crate) const HIGHLIGHT_FORMAT: TextureFormat = TextureFormat::R8Unorm;

fn premultiplied_blend() -> BlendState {
    BlendState {
        color: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::OneMinusSrcAlpha,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::OneMinusSrcAlpha,
            operation: BlendOperation::Add,
        },
    }
}

fn additive_blend() -> BlendState {
    BlendState {
        color: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        },
    }
}

/// Multiplies the destination by the fragment's transmittance.
///
/// The shadow transmittance target is cleared to `1`; each caster writes
/// `1 - opacity`, so overlapping casters accumulate multiplicatively.
fn transmittance_blend() -> BlendState {
    BlendState {
        color: BlendComponent {
            src_factor: BlendFactor::Dst,
            dst_factor: BlendFactor::Zero,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: BlendFactor::Dst,
            dst_factor: BlendFactor::Zero,
            operation: BlendOperation::Add,
        },
    }
}

/// The bind-group layouts shared by the pipelines.
#[derive(Debug)]
pub(crate) struct PassLayouts {
    pub frame: BindGroupLayout,
    pub draw: BindGroupLayout,
    pub scene_texture: BindGroupLayout,
    pub effects_texture: BindGroupLayout,
    pub highlight_dilate: BindGroupLayout,
    pub highlight_composite: BindGroupLayout,
    pub shadow: BindGroupLayout,
    /// The local shadow EVSM blur group.
    pub local_shadow_blur: BindGroupLayout,
    pub blur: BindGroupLayout,
    pub bloom: BindGroupLayout,
    pub fullscreen: BindGroupLayout,
    pub sun_rays: BindGroupLayout,
    pub tonemap: BindGroupLayout,
    pub cloud: BindGroupLayout,
    pub cloud_composite: BindGroupLayout,
    pub effects: BindGroupLayout,
    pub grass: BindGroupLayout,
    pub terrain_detail: BindGroupLayout,
    pub ssao_depth: BindGroupLayout,
    pub ssao_mip: BindGroupLayout,
    pub ssao_occlusion: BindGroupLayout,
    pub ssao_blur: BindGroupLayout,
    pub ssao_composite: BindGroupLayout,
    /// The glass pass's own albedo texture group: one image plus a sampler, so
    /// the pass stays inside the per-stage sampled-texture limit.
    pub glass_texture: BindGroupLayout,
    /// The glass pass's scene colour and depth source.
    pub glass_source: BindGroupLayout,
}

impl PassLayouts {
    /// Builds the layouts from the shader binding tables.
    pub fn new(device: &wgpu::Device) -> Self {
        let mut scene =
            shaders::create_bind_group_layouts(device, shaders::shader("scene")).into_iter();
        let frame = scene.next().expect("scene shader has a frame group");
        let draw = scene.next().expect("scene shader has a draw group");
        let texture = scene.next().expect("scene shader has a texture group");
        let scene_texture = texture;
        let terrain_detail = shaders::create_bind_group_layouts(device, shaders::shader("terrain"))
            .into_iter()
            .nth(2)
            .expect("terrain shader has a detail group");
        let local_shadow_blur = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("local_shadow_blur"),
        ));
        let mut glass_layouts =
            shaders::create_bind_group_layouts(device, shaders::shader("glass")).into_iter();
        let _glass_frame = glass_layouts.next();
        let _glass_draw = glass_layouts.next();
        let glass_texture = glass_layouts
            .next()
            .expect("glass shader has a texture group");
        let glass_source = glass_layouts
            .next()
            .expect("glass shader has a scene source group");
        let shadow = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("shadow"),
        ));
        let highlight_dilate = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("highlight_dilate"),
        ));
        let highlight_composite = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("highlight_composite"),
        ));
        let blur = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("blur"),
        ));
        let bloom = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("bloom"),
        ));
        let fullscreen = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("fullscreen"),
        ));
        let sun_rays = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("sun_rays"),
        ));
        let tonemap = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("tonemap"),
        ));
        let mut grass =
            shaders::create_bind_group_layouts(device, shaders::shader("grass")).into_iter();
        let _grass_frame = grass.next().expect("grass shader has a frame group");
        let grass_params = grass.next().expect("grass shader has a params group");
        let ssao_depth = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("ssao_depth"),
        ));
        let ssao_mip = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("ssao_mip"),
        ));
        let ssao_occlusion = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("ssao_occlusion"),
        ));
        let ssao_blur = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("ssao_blur"),
        ));
        let ssao_composite = only_layout(shaders::create_bind_group_layouts(
            device,
            shaders::shader("ssao_composite"),
        ));
        let mut clouds =
            shaders::create_bind_group_layouts(device, shaders::shader("clouds")).into_iter();
        let _clouds_frame = clouds.next().expect("cloud shader has a frame group");
        let cloud = clouds.next().expect("cloud shader has a cloud group");
        let mut cloud_composite =
            shaders::create_bind_group_layouts(device, shaders::shader("cloud_composite"))
                .into_iter();
        let _composite_frame = cloud_composite
            .next()
            .expect("cloud composite shader has an unused frame group");
        let cloud_composite = cloud_composite
            .next()
            .expect("cloud composite shader has a texture group");
        let mut effects =
            shaders::create_bind_group_layouts(device, shaders::shader("effects")).into_iter();
        let _effects_frame = effects.next().expect("effects shader has a frame group");
        let effects_layout = effects.next().expect("effects shader has a draw group");
        let effects_texture = effects.next().expect("effects shader has a texture group");
        Self {
            frame,
            draw,
            scene_texture,
            effects_texture,
            highlight_dilate,
            highlight_composite,
            shadow,
            local_shadow_blur,
            blur,
            bloom,
            fullscreen,
            sun_rays,
            tonemap,
            cloud,
            cloud_composite,
            effects: effects_layout,
            grass: grass_params,
            terrain_detail,
            ssao_depth,
            ssao_mip,
            ssao_occlusion,
            ssao_blur,
            ssao_composite,
            glass_texture,
            glass_source,
        }
    }
}

/// The screen-space ambient-occlusion pipelines.
///
/// Built in the same module as the rest of the pass registry; the chain that
/// records them lives in [`super::ssao`].
#[derive(Debug)]
pub(crate) struct SsaoPipelines {
    /// Full-resolution depth prepass, meshes.
    pub prepass: RenderPipeline,
    /// Full-resolution depth prepass, terrain.
    pub prepass_terrain: RenderPipeline,
    /// Half-resolution minimum-depth downsample.
    pub depth_down: RenderPipeline,
    /// One level of the minimum-depth pyramid.
    pub depth_mip: RenderPipeline,
    /// The occlusion kernel.
    pub occlusion: RenderPipeline,
    /// Separable depth-aware blur; the uniform picks the axis.
    pub blur: RenderPipeline,
    /// Full-resolution depth-aware composite.
    pub composite: RenderPipeline,
}

impl SsaoPipelines {
    /// Compiles every SSAO pipeline.
    pub fn new(device: &wgpu::Device, layouts: &PassLayouts) -> Self {
        let prepass_module = shaders::create_module(device, shaders::shader("ssao_prepass"));
        let depth_module = shaders::create_module(device, shaders::shader("ssao_depth"));
        let mip_module = shaders::create_module(device, shaders::shader("ssao_mip"));
        let occlusion_module = shaders::create_module(device, shaders::shader("ssao_occlusion"));
        let blur_module = shaders::create_module(device, shaders::shader("ssao_blur"));
        let composite_module = shaders::create_module(device, shaders::shader("ssao_composite"));
        let prepass_layout = pipeline_layout(
            device,
            "rbx-render ssao prepass",
            &[layouts.frame.clone(), layouts.draw.clone()],
        );
        let prepass = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render ssao prepass",
                layout: &prepass_layout,
                vertex: &prepass_module,
                fragment: None,
                buffers: &[Some(vertex_layout())],
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let prepass_terrain = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render ssao prepass terrain",
                layout: &prepass_layout,
                vertex: &prepass_module,
                fragment: None,
                buffers: &[Some(terrain_vertex_layout())],
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let depth_layout = pipeline_layout(
            device,
            "rbx-render ssao depth",
            std::slice::from_ref(&layouts.ssao_depth),
        );
        let mip_layout = pipeline_layout(
            device,
            "rbx-render ssao mip",
            std::slice::from_ref(&layouts.ssao_mip),
        );
        let occlusion_layout = pipeline_layout(
            device,
            "rbx-render ssao occlusion",
            std::slice::from_ref(&layouts.ssao_occlusion),
        );
        let blur_layout = pipeline_layout(
            device,
            "rbx-render ssao blur",
            std::slice::from_ref(&layouts.ssao_blur),
        );
        let composite_layout = pipeline_layout(
            device,
            "rbx-render ssao composite",
            std::slice::from_ref(&layouts.ssao_composite),
        );
        Self {
            prepass,
            prepass_terrain,
            depth_down: fullscreen_pipeline(
                device,
                "rbx-render ssao depth down",
                &depth_layout,
                &depth_module,
                &depth_module,
                TextureFormat::R32Float,
                None,
            ),
            depth_mip: fullscreen_pipeline(
                device,
                "rbx-render ssao depth mip",
                &mip_layout,
                &mip_module,
                &mip_module,
                TextureFormat::R32Float,
                None,
            ),
            occlusion: fullscreen_pipeline(
                device,
                "rbx-render ssao occlusion",
                &occlusion_layout,
                &occlusion_module,
                &occlusion_module,
                super::ssao::SSAO_FORMAT,
                None,
            ),
            blur: fullscreen_pipeline(
                device,
                "rbx-render ssao blur",
                &blur_layout,
                &blur_module,
                &blur_module,
                super::ssao::SSAO_FORMAT,
                None,
            ),
            composite: fullscreen_pipeline(
                device,
                "rbx-render ssao composite",
                &composite_layout,
                &composite_module,
                &composite_module,
                HIGHLIGHT_FORMAT,
                None,
            ),
        }
    }
}

fn only_layout(mut layouts: Vec<BindGroupLayout>) -> BindGroupLayout {
    layouts
        .drain(..)
        .next()
        .expect("every pass shader declares a bind group")
}

/// The mesh pipelines for the three surface blend modes.
#[derive(Debug)]
pub(crate) struct ScenePipelines {
    pub opaque: RenderPipeline,
    pub opaque_double: RenderPipeline,
    pub transparent: RenderPipeline,
    pub transparent_double: RenderPipeline,
    /// Glass reads the resolved scene, so it has no depth attachment of its
    /// own and does its depth test against the scene depth texture.
    pub glass: RenderPipeline,
    pub glass_double: RenderPipeline,
    /// ForceField draws its own hexagon pattern.
    pub forcefield: RenderPipeline,
    pub forcefield_double: RenderPipeline,
}

/// Every pipeline the backend owns.
#[derive(Debug)]
pub(crate) struct Pipelines {
    pub scene: ScenePipelines,
    pub terrain_solid: RenderPipeline,
    pub terrain_water: RenderPipeline,
    pub shadow: RenderPipeline,
    pub shadow_terrain: RenderPipeline,
    pub shadow_transmit: RenderPipeline,
    pub shadow_transmit_terrain: RenderPipeline,
    /// The local shadow depth pass. Unlike the sun pass it keeps both faces:
    /// a point light above an upright box sees the box's top face as its
    /// silhouette, and that face is front-facing to the light.
    pub local_shadow_depth: RenderPipeline,
    /// The local shadow depth pass for terrain geometry.
    pub local_shadow_depth_terrain: RenderPipeline,
    /// The local shadow EVSM moment pass (horizontal from depth, vertical
    /// from the intermediate moments).
    pub local_shadow_blur: RenderPipeline,
    pub highlight_mask_ontop: RenderPipeline,
    pub highlight_mask_occluded: RenderPipeline,
    pub highlight_dilate: RenderPipeline,
    pub highlight_composite: RenderPipeline,
    pub sky: RenderPipeline,
    pub clouds: RenderPipeline,
    pub cloud_composite: RenderPipeline,
    pub blur: RenderPipeline,
    /// Additive bloom shader: the tent upsample accumulates into the
    /// next-higher level instead of overwriting it.
    pub bloom: RenderPipeline,
    /// Additive fullscreen copy, used to accumulate the blurred bright level
    /// into the bloom result.
    pub fullscreen_add: RenderPipeline,
    pub sun_rays: RenderPipeline,
    pub tonemap: RenderPipeline,
    pub effects: RenderPipeline,
    pub grass: RenderPipeline,
    pub grass_shadow: RenderPipeline,
    pub ssao: SsaoPipelines,
    fullscreen_layout: PipelineLayout,
    final_pipelines: HashMap<TextureFormat, RenderPipeline>,
}

struct PipelineRequest<'a> {
    label: &'a str,
    layout: &'a PipelineLayout,
    vertex: &'a ShaderModule,
    fragment: Option<&'a ShaderModule>,
    buffers: &'a [Option<VertexBufferLayout<'a>>],
    depth: Option<DepthStencilState>,
    blend: Option<BlendState>,
    format: TextureFormat,
    cull: Option<wgpu::Face>,
}

fn create_pipeline(device: &wgpu::Device, request: PipelineRequest<'_>) -> RenderPipeline {
    let PipelineRequest {
        label,
        layout,
        vertex,
        fragment,
        buffers,
        depth,
        blend,
        format,
        cull,
    } = request;
    let targets = [Some(ColorTargetState {
        format,
        blend,
        write_mask: ColorWrites::ALL,
    })];
    let fragment = fragment.map(|module| FragmentState {
        module,
        entry_point: Some("fs_main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        targets: &targets,
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: VertexState {
            module: vertex,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: cull,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: depth,
        multisample: MultisampleState::default(),
        fragment,
        multiview_mask: None,
        cache: None,
    })
}

fn depth_state(write: bool, compare: CompareFunction, bias: DepthBiasState) -> DepthStencilState {
    DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: StencilState::default(),
        bias,
    }
}

#[allow(clippy::too_many_arguments)]
fn mesh_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &PipelineLayout,
    vertex: &ShaderModule,
    fragment: &ShaderModule,
    blend: Option<BlendState>,
    depth_write: bool,
    cull: Option<wgpu::Face>,
) -> RenderPipeline {
    let buffers = [Some(vertex_layout())];
    create_pipeline(
        device,
        PipelineRequest {
            label,
            layout,
            vertex,
            fragment: Some(fragment),
            buffers: &buffers,
            depth: Some(depth_state(
                depth_write,
                CompareFunction::Less,
                DepthBiasState::default(),
            )),
            blend,
            format: HDR_FORMAT,
            cull,
        },
    )
}

/// A mesh pipeline with no depth attachment: the pass it draws in reads the
/// scene depth as a texture instead.
fn mesh_pipeline_no_depth(
    device: &wgpu::Device,
    label: &str,
    layout: &PipelineLayout,
    vertex: &ShaderModule,
    fragment: &ShaderModule,
    blend: Option<BlendState>,
    cull: Option<wgpu::Face>,
) -> RenderPipeline {
    let buffers = [Some(vertex_layout())];
    create_pipeline(
        device,
        PipelineRequest {
            label,
            layout,
            vertex,
            fragment: Some(fragment),
            buffers: &buffers,
            depth: None,
            blend,
            format: HDR_FORMAT,
            cull,
        },
    )
}

fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &PipelineLayout,
    vertex: &ShaderModule,
    fragment: &ShaderModule,
    format: TextureFormat,
    blend: Option<BlendState>,
) -> RenderPipeline {
    create_pipeline(
        device,
        PipelineRequest {
            label,
            layout,
            vertex,
            fragment: Some(fragment),
            buffers: &[],
            depth: None,
            blend,
            format,
            cull: None,
        },
    )
}

impl Pipelines {
    /// Compiles every pipeline.
    pub fn new(device: &wgpu::Device, layouts: &PassLayouts) -> Self {
        let scene_module = shaders::create_module(device, shaders::shader("scene"));
        let terrain_module = shaders::create_module(device, shaders::shader("terrain"));
        let shadow_module = shaders::create_module(device, shaders::shader("shadow"));
        let sky_module = shaders::create_module(device, shaders::shader("sky"));
        let clouds_module = shaders::create_module(device, shaders::shader("clouds"));
        let cloud_composite_module =
            shaders::create_module(device, shaders::shader("cloud_composite"));
        let blur_module = shaders::create_module(device, shaders::shader("blur"));
        let bloom_module = shaders::create_module(device, shaders::shader("bloom"));
        let fullscreen_module = shaders::create_module(device, shaders::shader("fullscreen"));
        let sun_rays_module = shaders::create_module(device, shaders::shader("sun_rays"));
        let tonemap_module = shaders::create_module(device, shaders::shader("tonemap"));
        let effects_module = shaders::create_module(device, shaders::shader("effects"));
        let grass_module = shaders::create_module(device, shaders::shader("grass"));
        let grass_shadow_module = shaders::create_module(device, shaders::shader("grass_shadow"));
        let glass_module = shaders::create_module(device, shaders::shader("glass"));
        let forcefield_module = shaders::create_module(device, shaders::shader("forcefield"));
        let shadow_transmit_module =
            shaders::create_module(device, shaders::shader("shadow_transmit"));
        let local_shadow_blur_module =
            shaders::create_module(device, shaders::shader("local_shadow_blur"));
        let highlight_mask_module =
            shaders::create_module(device, shaders::shader("highlight_mask"));
        let highlight_dilate_module =
            shaders::create_module(device, shaders::shader("highlight_dilate"));
        let highlight_composite_module =
            shaders::create_module(device, shaders::shader("highlight_composite"));
        let scene_layout = pipeline_layout(
            device,
            "rbx-render scene",
            &[
                layouts.frame.clone(),
                layouts.draw.clone(),
                layouts.scene_texture.clone(),
            ],
        );
        let glass_layout = pipeline_layout(
            device,
            "rbx-render glass",
            &[
                layouts.frame.clone(),
                layouts.draw.clone(),
                layouts.glass_texture.clone(),
                layouts.glass_source.clone(),
            ],
        );
        let shadow_layout = pipeline_layout(
            device,
            "rbx-render shadow",
            &[layouts.shadow.clone(), layouts.draw.clone()],
        );
        let sky_layout = pipeline_layout(
            device,
            "rbx-render sky",
            std::slice::from_ref(&layouts.frame),
        );
        let clouds_layout = pipeline_layout(
            device,
            "rbx-render clouds",
            &[layouts.frame.clone(), layouts.cloud.clone()],
        );
        let cloud_composite_layout = pipeline_layout(
            device,
            "rbx-render cloud composite",
            &[layouts.frame.clone(), layouts.cloud_composite.clone()],
        );
        let blur_layout = pipeline_layout(
            device,
            "rbx-render blur",
            std::slice::from_ref(&layouts.blur),
        );
        let bloom_layout = pipeline_layout(
            device,
            "rbx-render bloom",
            std::slice::from_ref(&layouts.bloom),
        );
        let fullscreen_layout = pipeline_layout(
            device,
            "rbx-render fullscreen",
            std::slice::from_ref(&layouts.fullscreen),
        );
        let sun_rays_layout = pipeline_layout(
            device,
            "rbx-render sun rays",
            std::slice::from_ref(&layouts.sun_rays),
        );
        let tonemap_layout = pipeline_layout(
            device,
            "rbx-render tonemap",
            std::slice::from_ref(&layouts.tonemap),
        );
        let ssao = SsaoPipelines::new(device, layouts);
        let effects_pipeline_layout = pipeline_layout(
            device,
            "rbx-render effects",
            &[
                layouts.frame.clone(),
                layouts.effects.clone(),
                layouts.effects_texture.clone(),
            ],
        );
        let grass_layout = pipeline_layout(
            device,
            "rbx-render grass",
            &[layouts.frame.clone(), layouts.grass.clone()],
        );
        let grass_shadow_layout = pipeline_layout(
            device,
            "rbx-render grass shadow",
            &[layouts.shadow.clone(), layouts.grass.clone()],
        );
        let highlight_mask_layout = pipeline_layout(
            device,
            "rbx-render highlight mask",
            &[layouts.frame.clone(), layouts.draw.clone()],
        );
        let highlight_dilate_layout = pipeline_layout(
            device,
            "rbx-render highlight dilate",
            std::slice::from_ref(&layouts.highlight_dilate),
        );
        let highlight_composite_layout = pipeline_layout(
            device,
            "rbx-render highlight composite",
            std::slice::from_ref(&layouts.highlight_composite),
        );
        let scene = ScenePipelines {
            opaque: mesh_pipeline(
                device,
                "rbx-render opaque single",
                &scene_layout,
                &scene_module,
                &scene_module,
                None,
                true,
                Some(wgpu::Face::Back),
            ),
            opaque_double: mesh_pipeline(
                device,
                "rbx-render opaque double",
                &scene_layout,
                &scene_module,
                &scene_module,
                None,
                true,
                None,
            ),
            transparent: mesh_pipeline(
                device,
                "rbx-render transparent single",
                &scene_layout,
                &scene_module,
                &scene_module,
                Some(premultiplied_blend()),
                false,
                Some(wgpu::Face::Back),
            ),
            transparent_double: mesh_pipeline(
                device,
                "rbx-render transparent double",
                &scene_layout,
                &scene_module,
                &scene_module,
                Some(premultiplied_blend()),
                false,
                None,
            ),
            glass: mesh_pipeline_no_depth(
                device,
                "rbx-render glass single",
                &glass_layout,
                &glass_module,
                &glass_module,
                Some(premultiplied_blend()),
                Some(wgpu::Face::Back),
            ),
            glass_double: mesh_pipeline_no_depth(
                device,
                "rbx-render glass double",
                &glass_layout,
                &glass_module,
                &glass_module,
                Some(premultiplied_blend()),
                None,
            ),
            forcefield: mesh_pipeline(
                device,
                "rbx-render forcefield single",
                &scene_layout,
                &scene_module,
                &forcefield_module,
                Some(additive_blend()),
                false,
                Some(wgpu::Face::Back),
            ),
            forcefield_double: mesh_pipeline(
                device,
                "rbx-render forcefield double",
                &scene_layout,
                &scene_module,
                &forcefield_module,
                Some(additive_blend()),
                false,
                None,
            ),
        };
        // The terrain shader keeps the shared group indices: group 2 carries
        // the terrain detail resources.
        let terrain_layout = pipeline_layout(
            device,
            "rbx-render terrain",
            &[
                layouts.frame.clone(),
                layouts.draw.clone(),
                layouts.terrain_detail.clone(),
            ],
        );
        let local_shadow_blur_layout = pipeline_layout(
            device,
            "rbx-render local shadow blur",
            std::slice::from_ref(&layouts.local_shadow_blur),
        );
        let local_shadow_blur = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render local shadow blur",
                layout: &local_shadow_blur_layout,
                vertex: &local_shadow_blur_module,
                fragment: Some(&local_shadow_blur_module),
                buffers: &[],
                depth: None,
                blend: None,
                format: wgpu::TextureFormat::Rg16Float,
                cull: None,
            },
        );
        let terrain_solid = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render terrain solid",
                layout: &terrain_layout,
                vertex: &terrain_module,
                fragment: Some(&terrain_module),
                buffers: &[Some(terrain_vertex_layout())],
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: Some(wgpu::Face::Back),
            },
        );
        let terrain_water = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render terrain water",
                layout: &terrain_layout,
                vertex: &terrain_module,
                fragment: Some(&terrain_module),
                buffers: &[Some(terrain_vertex_layout())],
                depth: Some(depth_state(
                    false,
                    CompareFunction::Less,
                    DepthBiasState::default(),
                )),
                blend: Some(premultiplied_blend()),
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let shadow_buffers = [Some(vertex_layout())];
        let shadow = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render shadow",
                layout: &shadow_layout,
                vertex: &shadow_module,
                fragment: None,
                buffers: &shadow_buffers,
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: Some(wgpu::Face::Front),
            },
        );
        let shadow_terrain_buffers = [Some(terrain_vertex_layout())];
        let shadow_terrain = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render shadow terrain",
                layout: &shadow_layout,
                vertex: &shadow_module,
                fragment: None,
                buffers: &shadow_terrain_buffers,
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: Some(wgpu::Face::Front),
            },
        );
        let grass_buffers = [Some(grass_vertex_layout())];
        let grass = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render grass",
                layout: &grass_layout,
                vertex: &grass_module,
                fragment: Some(&grass_module),
                buffers: &grass_buffers,
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let grass_shadow = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render grass shadow",
                layout: &grass_shadow_layout,
                vertex: &grass_shadow_module,
                fragment: None,
                buffers: &grass_buffers,
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let local_shadow_depth = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render local shadow depth",
                layout: &shadow_layout,
                vertex: &shadow_module,
                fragment: None,
                buffers: &shadow_buffers,
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let local_shadow_depth_terrain = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render local shadow depth terrain",
                layout: &shadow_layout,
                vertex: &shadow_module,
                fragment: None,
                buffers: &shadow_terrain_buffers,
                depth: Some(depth_state(
                    true,
                    CompareFunction::Less,
                    DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let shadow_transmit = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render shadow transmittance",
                layout: &shadow_layout,
                vertex: &shadow_transmit_module,
                fragment: Some(&shadow_transmit_module),
                buffers: &shadow_buffers,
                depth: None,
                blend: Some(transmittance_blend()),
                format: HIGHLIGHT_FORMAT,
                cull: Some(wgpu::Face::Front),
            },
        );
        let shadow_transmit_terrain = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render shadow transmittance terrain",
                layout: &shadow_layout,
                vertex: &shadow_transmit_module,
                fragment: Some(&shadow_transmit_module),
                buffers: &shadow_terrain_buffers,
                depth: None,
                blend: Some(transmittance_blend()),
                format: HIGHLIGHT_FORMAT,
                cull: Some(wgpu::Face::Front),
            },
        );
        let highlight_mask_ontop = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render highlight mask on top",
                layout: &highlight_mask_layout,
                vertex: &highlight_mask_module,
                fragment: Some(&highlight_mask_module),
                buffers: &shadow_buffers,
                depth: Some(depth_state(
                    false,
                    CompareFunction::Always,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HIGHLIGHT_FORMAT,
                cull: None,
            },
        );
        let highlight_mask_occluded = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render highlight mask occluded",
                layout: &highlight_mask_layout,
                vertex: &highlight_mask_module,
                fragment: Some(&highlight_mask_module),
                buffers: &shadow_buffers,
                depth: Some(depth_state(
                    false,
                    CompareFunction::LessEqual,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HIGHLIGHT_FORMAT,
                cull: None,
            },
        );
        let highlight_dilate = fullscreen_pipeline(
            device,
            "rbx-render highlight dilate",
            &highlight_dilate_layout,
            &highlight_dilate_module,
            &highlight_dilate_module,
            HIGHLIGHT_FORMAT,
            None,
        );
        // Highlights are display-referred overlays: the composite writes the
        // fill and outline colours into the encoded display target after the
        // tonemap, so FillColor and OutlineColor appear as authored.
        let highlight_composite = fullscreen_pipeline(
            device,
            "rbx-render highlight composite",
            &highlight_composite_layout,
            &highlight_composite_module,
            &highlight_composite_module,
            FINAL_FORMAT,
            Some(premultiplied_blend()),
        );
        let sky = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render sky",
                layout: &sky_layout,
                vertex: &sky_module,
                fragment: Some(&sky_module),
                buffers: &[],
                depth: Some(depth_state(
                    false,
                    CompareFunction::Always,
                    DepthBiasState::default(),
                )),
                blend: None,
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let clouds = fullscreen_pipeline(
            device,
            "rbx-render clouds",
            &clouds_layout,
            &clouds_module,
            &clouds_module,
            HDR_FORMAT,
            None,
        );
        let cloud_composite = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render cloud composite",
                layout: &cloud_composite_layout,
                vertex: &cloud_composite_module,
                fragment: Some(&cloud_composite_module),
                buffers: &[],
                // The composite draws inside the scene pass, whose depth
                // attachment must match the pipeline state. It never tests
                // or writes depth: clouds lie behind every piece of geometry.
                depth: Some(depth_state(
                    false,
                    CompareFunction::Always,
                    DepthBiasState::default(),
                )),
                blend: Some(premultiplied_blend()),
                format: HDR_FORMAT,
                cull: None,
            },
        );
        let blur = fullscreen_pipeline(
            device,
            "rbx-render blur",
            &blur_layout,
            &blur_module,
            &blur_module,
            HDR_FORMAT,
            None,
        );
        let bloom = fullscreen_pipeline(
            device,
            "rbx-render bloom",
            &bloom_layout,
            &bloom_module,
            &bloom_module,
            HDR_FORMAT,
            Some(additive_blend()),
        );
        let fullscreen_copy = fullscreen_pipeline(
            device,
            "rbx-render final copy",
            &fullscreen_layout,
            &fullscreen_module,
            &fullscreen_module,
            FINAL_FORMAT,
            None,
        );
        let fullscreen_add = fullscreen_pipeline(
            device,
            "rbx-render fullscreen add",
            &fullscreen_layout,
            &fullscreen_module,
            &fullscreen_module,
            HDR_FORMAT,
            Some(additive_blend()),
        );
        let mut final_pipelines = HashMap::new();
        final_pipelines.insert(FINAL_FORMAT, fullscreen_copy);
        let sun_rays = fullscreen_pipeline(
            device,
            "rbx-render sun rays",
            &sun_rays_layout,
            &sun_rays_module,
            &sun_rays_module,
            HDR_FORMAT,
            Some(additive_blend()),
        );
        let tonemap = fullscreen_pipeline(
            device,
            "rbx-render tonemap",
            &tonemap_layout,
            &tonemap_module,
            &tonemap_module,
            FINAL_FORMAT,
            None,
        );
        let effects = create_pipeline(
            device,
            PipelineRequest {
                label: "rbx-render effects",
                layout: &effects_pipeline_layout,
                vertex: &effects_module,
                fragment: Some(&effects_module),
                buffers: &[Some(effect_vertex_layout())],
                depth: Some(depth_state(
                    false,
                    CompareFunction::Less,
                    DepthBiasState::default(),
                )),
                blend: Some(premultiplied_blend()),
                format: HDR_FORMAT,
                cull: None,
            },
        );
        Self {
            scene,
            terrain_solid,
            terrain_water,
            shadow,
            shadow_terrain,
            shadow_transmit,
            shadow_transmit_terrain,
            local_shadow_depth,
            local_shadow_depth_terrain,
            local_shadow_blur,
            highlight_mask_ontop,
            highlight_mask_occluded,
            highlight_dilate,
            highlight_composite,
            sky,
            clouds,
            cloud_composite,
            blur,
            bloom,
            fullscreen_add,
            sun_rays,
            tonemap,
            effects,
            grass,
            grass_shadow,
            ssao,
            fullscreen_layout,
            final_pipelines,
        }
    }

    /// The final blit pipeline for a host target format.
    pub fn final_pipeline(
        &mut self,
        device: &wgpu::Device,
        format: TextureFormat,
    ) -> RenderPipeline {
        if let Some(pipeline) = self.final_pipelines.get(&format) {
            return pipeline.clone();
        }
        let module = shaders::create_module(device, shaders::shader("fullscreen"));
        let pipeline = fullscreen_pipeline(
            device,
            "rbx-render final target",
            &self.fullscreen_layout,
            &module,
            &module,
            format,
            None,
        );
        self.final_pipelines.insert(format, pipeline.clone());
        pipeline
    }
}

fn pipeline_layout(
    device: &wgpu::Device,
    label: &str,
    layouts: &[BindGroupLayout],
) -> PipelineLayout {
    let entries: Vec<Option<&BindGroupLayout>> = layouts.iter().map(Some).collect();
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &entries,
        immediate_size: 0,
    })
}
