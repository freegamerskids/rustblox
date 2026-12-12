//! WGSL modules, the binding specification they are built from and the
//! no-GPU validation tests.
//!
//! Every shader is authored for this crate from `docs/spec/rendering.md`.
//! Rust builds the bind-group layouts from the same [`BindingSpec`] table the
//! tests compare against the parsed shader interfaces, so a binding cannot
//! drift between the WGSL and the pipeline layouts without a test failing.

use std::borrow::Cow;

use wgpu::ShaderStages;

/// The shared WGSL prelude prepended to every pass module.
pub(crate) const COMMON: &str = include_str!("../../shaders/common.wgsl");

/// How one shader binding is declared in WGSL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BindingKind {
    /// A uniform buffer.
    Uniform,
    /// A read-only storage buffer.
    StorageRead,
    /// A sampled float 2D texture.
    Texture,
    /// A sampled float 2D texture that is not filterable (e.g. `R32Float`),
    /// read with an explicit level of detail.
    UnfilterableTexture,
    /// A sampled float 2D texture array.
    TextureArray,
    /// A sampled float 3D texture.
    Texture3d,
    /// A sampled float cubemap.
    CubeTexture,
    /// A depth texture.
    DepthTexture,
    /// A sampled depth texture array (the local-light shadow depth maps).
    DepthArray,
    /// A filtering sampler for colour textures.
    FilteringSampler,
    /// A non-filtering sampler for depth textures.
    NonFilteringSampler,
}

/// One binding in a shader's resource interface.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BindingSpec {
    /// Bind group index.
    pub group: u32,
    /// Binding index inside the group.
    pub binding: u32,
    /// Resource kind.
    pub kind: BindingKind,
    /// Shader stages that see the resource.
    pub visibility: ShaderStages,
}

/// A shader module and its resource interface.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShaderDef {
    /// Registry name, also the module label.
    pub name: &'static str,
    /// The WGSL body without the shared prelude.
    pub body: &'static str,
    /// The resource interface.
    pub bindings: &'static [BindingSpec],
}

const fn binding(
    group: u32,
    binding: u32,
    kind: BindingKind,
    visibility: ShaderStages,
) -> BindingSpec {
    BindingSpec {
        group,
        binding,
        kind,
        visibility,
    }
}

const SCENE_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(0, 1, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        3,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
    binding(0, 4, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 5, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 6, BindingKind::CubeTexture, ShaderStages::FRAGMENT),
    binding(0, 7, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 8, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 9, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 10, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 11, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 12, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 13, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 14, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 15, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 19, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 20, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 21, BindingKind::Texture3d, ShaderStages::FRAGMENT),
    binding(0, 22, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(2, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 1, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(2, 2, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 3, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 4, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 5, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 6, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 16, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 17, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 18, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const GLASS_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(2, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 1, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(3, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(3, 1, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(3, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(
        3,
        3,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
    binding(3, 4, BindingKind::CubeTexture, ShaderStages::FRAGMENT),
    binding(3, 5, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const FORCEFIELD_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(2, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 1, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const TERRAIN_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(0, 1, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        3,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
    binding(0, 4, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 5, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 6, BindingKind::CubeTexture, ShaderStages::FRAGMENT),
    binding(0, 7, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 10, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 11, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 12, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 13, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 14, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 15, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 19, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 20, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 21, BindingKind::Texture3d, ShaderStages::FRAGMENT),
    binding(0, 22, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(2, 0, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(2, 1, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 16, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 17, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 18, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const GRASS_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(0, 1, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        3,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
    binding(0, 4, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 5, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 10, BindingKind::TextureArray, ShaderStages::FRAGMENT),
    binding(0, 13, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX),
];

const GRASS_SHADOW_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX),
];

const SSAO_PREPASS_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX),
];

const SSAO_DEPTH_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        2,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
];

const SSAO_MIP_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(
        0,
        1,
        BindingKind::UnfilterableTexture,
        ShaderStages::FRAGMENT,
    ),
    binding(
        0,
        2,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
];

const SSAO_OCCLUSION_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(
        0,
        1,
        BindingKind::UnfilterableTexture,
        ShaderStages::FRAGMENT,
    ),
    binding(
        0,
        2,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
];

const SSAO_BLUR_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const SSAO_COMPOSITE_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 3, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        4,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
];

const EFFECTS_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(0, 1, BindingKind::StorageRead, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        3,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
    binding(0, 4, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 5, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(2, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 1, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(2, 2, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 3, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(2, 4, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 5, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const SHADOW_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX),
];

const SHADOW_TRANSMIT_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX),
];

const LOCAL_SHADOW_BLUR_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::DepthArray, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::TextureArray, ShaderStages::FRAGMENT),
];

const HIGHLIGHT_MASK_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX),
    binding(1, 0, BindingKind::Uniform, ShaderStages::VERTEX),
];

const HIGHLIGHT_DILATE_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const HIGHLIGHT_COMPOSITE_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 3, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const SKY_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 6, BindingKind::CubeTexture, ShaderStages::FRAGMENT),
    binding(0, 7, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 8, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 9, BindingKind::Texture, ShaderStages::FRAGMENT),
];

const WORLD_GUI_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::VERTEX_FRAGMENT),
    binding(1, 0, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(2, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(2, 1, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const BLUR_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(0, 3, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
];

const BLOOM_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const CLOUD_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 6, BindingKind::CubeTexture, ShaderStages::FRAGMENT),
    binding(0, 7, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
    binding(1, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(1, 1, BindingKind::Texture3d, ShaderStages::FRAGMENT),
    binding(1, 2, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const CLOUD_COMPOSITE_BINDINGS: &[BindingSpec] = &[
    binding(1, 0, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(1, 1, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

const FULLSCREEN_BINDINGS: &[BindingSpec] = BLOOM_BINDINGS;

const SUN_RAYS_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::DepthTexture, ShaderStages::FRAGMENT),
    binding(
        0,
        2,
        BindingKind::NonFilteringSampler,
        ShaderStages::FRAGMENT,
    ),
];

const TONEMAP_BINDINGS: &[BindingSpec] = &[
    binding(0, 0, BindingKind::Uniform, ShaderStages::FRAGMENT),
    binding(0, 1, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 2, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 3, BindingKind::Texture, ShaderStages::FRAGMENT),
    binding(0, 4, BindingKind::FilteringSampler, ShaderStages::FRAGMENT),
];

/// Every shader the backend compiles.
pub(crate) const SHADERS: &[ShaderDef] = &[
    ShaderDef {
        name: "scene",
        body: include_str!("../../shaders/scene.wgsl"),
        bindings: SCENE_BINDINGS,
    },
    ShaderDef {
        name: "glass",
        body: include_str!("../../shaders/glass.wgsl"),
        bindings: GLASS_BINDINGS,
    },
    ShaderDef {
        name: "forcefield",
        body: include_str!("../../shaders/forcefield.wgsl"),
        bindings: FORCEFIELD_BINDINGS,
    },
    ShaderDef {
        name: "terrain",
        body: include_str!("../../shaders/terrain.wgsl"),
        bindings: TERRAIN_BINDINGS,
    },
    ShaderDef {
        name: "grass",
        body: include_str!("../../shaders/grass.wgsl"),
        bindings: GRASS_BINDINGS,
    },
    ShaderDef {
        name: "grass_shadow",
        body: include_str!("../../shaders/grass_shadow.wgsl"),
        bindings: GRASS_SHADOW_BINDINGS,
    },
    ShaderDef {
        name: "effects",
        body: include_str!("../../shaders/effects.wgsl"),
        bindings: EFFECTS_BINDINGS,
    },
    ShaderDef {
        name: "shadow",
        body: include_str!("../../shaders/shadow.wgsl"),
        bindings: SHADOW_BINDINGS,
    },
    ShaderDef {
        name: "sky",
        body: include_str!("../../shaders/sky.wgsl"),
        bindings: SKY_BINDINGS,
    },
    ShaderDef {
        name: "clouds",
        body: include_str!("../../shaders/clouds.wgsl"),
        bindings: CLOUD_BINDINGS,
    },
    ShaderDef {
        name: "cloud_composite",
        body: include_str!("../../shaders/cloud_composite.wgsl"),
        bindings: CLOUD_COMPOSITE_BINDINGS,
    },
    ShaderDef {
        name: "blur",
        body: include_str!("../../shaders/blur.wgsl"),
        bindings: BLUR_BINDINGS,
    },
    ShaderDef {
        name: "bloom",
        body: include_str!("../../shaders/bloom.wgsl"),
        bindings: BLOOM_BINDINGS,
    },
    ShaderDef {
        name: "fullscreen",
        body: include_str!("../../shaders/fullscreen.wgsl"),
        bindings: FULLSCREEN_BINDINGS,
    },
    ShaderDef {
        name: "sun_rays",
        body: include_str!("../../shaders/sun_rays.wgsl"),
        bindings: SUN_RAYS_BINDINGS,
    },
    ShaderDef {
        name: "tonemap",
        body: include_str!("../../shaders/tonemap.wgsl"),
        bindings: TONEMAP_BINDINGS,
    },
    ShaderDef {
        name: "shadow_transmit",
        body: include_str!("../../shaders/shadow_transmit.wgsl"),
        bindings: SHADOW_TRANSMIT_BINDINGS,
    },
    ShaderDef {
        name: "local_shadow_blur",
        body: include_str!("../../shaders/local_shadow_blur.wgsl"),
        bindings: LOCAL_SHADOW_BLUR_BINDINGS,
    },
    ShaderDef {
        name: "highlight_mask",
        body: include_str!("../../shaders/highlight_mask.wgsl"),
        bindings: HIGHLIGHT_MASK_BINDINGS,
    },
    ShaderDef {
        name: "highlight_dilate",
        body: include_str!("../../shaders/highlight_dilate.wgsl"),
        bindings: HIGHLIGHT_DILATE_BINDINGS,
    },
    ShaderDef {
        name: "highlight_composite",
        body: include_str!("../../shaders/highlight_composite.wgsl"),
        bindings: HIGHLIGHT_COMPOSITE_BINDINGS,
    },
    ShaderDef {
        name: "world_gui",
        body: include_str!("../../shaders/world_gui.wgsl"),
        bindings: WORLD_GUI_BINDINGS,
    },
    ShaderDef {
        name: "ssao_prepass",
        body: include_str!("../../shaders/ssao_prepass.wgsl"),
        bindings: SSAO_PREPASS_BINDINGS,
    },
    ShaderDef {
        name: "ssao_depth",
        body: include_str!("../../shaders/ssao_depth_down.wgsl"),
        bindings: SSAO_DEPTH_BINDINGS,
    },
    ShaderDef {
        name: "ssao_mip",
        body: include_str!("../../shaders/ssao_depth_mip.wgsl"),
        bindings: SSAO_MIP_BINDINGS,
    },
    ShaderDef {
        name: "ssao_occlusion",
        body: include_str!("../../shaders/ssao_occlusion.wgsl"),
        bindings: SSAO_OCCLUSION_BINDINGS,
    },
    ShaderDef {
        name: "ssao_blur",
        body: include_str!("../../shaders/ssao_blur.wgsl"),
        bindings: SSAO_BLUR_BINDINGS,
    },
    ShaderDef {
        name: "ssao_composite",
        body: include_str!("../../shaders/ssao_composite.wgsl"),
        bindings: SSAO_COMPOSITE_BINDINGS,
    },
];

/// Looks up a shader definition by name.
pub(crate) fn shader(name: &str) -> &'static ShaderDef {
    SHADERS
        .iter()
        .find(|shader| shader.name == name)
        .unwrap_or(&SHADERS[0])
}

/// The assembled WGSL source for a shader, with the shared prelude prepended.
pub(crate) fn source(def: &ShaderDef) -> String {
    format!("{COMMON}\n{}", def.body)
}

/// Creates a shader module from a definition.
pub(crate) fn create_module(device: &wgpu::Device, def: &ShaderDef) -> wgpu::ShaderModule {
    let source = source(def);
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(def.name),
        source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)),
    })
}

/// The number of bind groups a shader declares.
pub(crate) fn group_count(def: &ShaderDef) -> usize {
    def.bindings
        .iter()
        .map(|binding| binding.group as usize + 1)
        .max()
        .unwrap_or(0)
}

fn binding_type(kind: BindingKind) -> wgpu::BindingType {
    match kind {
        BindingKind::Uniform => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        BindingKind::StorageRead => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        BindingKind::Texture => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        BindingKind::UnfilterableTexture => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        BindingKind::TextureArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        BindingKind::Texture3d => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        BindingKind::CubeTexture => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::Cube,
            multisampled: false,
        },
        BindingKind::DepthTexture => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        BindingKind::DepthArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        BindingKind::FilteringSampler => {
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)
        }
        BindingKind::NonFilteringSampler => {
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering)
        }
    }
}

/// Builds the bind-group layouts for a shader from its binding table.
pub(crate) fn create_bind_group_layouts(
    device: &wgpu::Device,
    def: &ShaderDef,
) -> Vec<wgpu::BindGroupLayout> {
    (0..group_count(def))
        .map(|group| {
            let mut entries: Vec<wgpu::BindGroupLayoutEntry> = def
                .bindings
                .iter()
                .filter(|binding| binding.group as usize == group)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding: binding.binding,
                    visibility: binding.visibility,
                    ty: binding_type(binding.kind),
                    count: None,
                })
                .collect();
            entries.sort_by_key(|entry| entry.binding);
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(def.name),
                entries: &entries,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use wgpu::naga;

    use super::{BindingKind, COMMON, SHADERS, ShaderDef, source};
    use crate::gpu::uniforms::{
        BloomUniforms, BlurUniforms, CloudUniforms, DrawUniforms, EffectUniforms, FrameUniforms,
        FullscreenUniforms, GrassUniforms, HighlightCompositeUniforms, HighlightDilateUniforms,
        LightUniform, LocalShadowBlurUniforms, LocalShadowUniforms, ShadowUniforms,
        SunRaysUniforms, TonemapUniforms,
    };

    fn validate(def: &ShaderDef) {
        let text = source(def);
        let module = naga::front::wgsl::parse_str(&text)
            .unwrap_or_else(|error| panic!("{} does not parse: {error:?}", def.name));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator.validate(&module).unwrap_or_else(|error| {
            panic!(
                "{} does not validate: {error} / {:?}",
                def.name,
                error.as_inner()
            )
        });
    }

    #[test]
    fn every_shader_parses_and_validates() {
        for def in SHADERS {
            validate(def);
        }
    }

    #[test]
    fn common_prelude_is_a_valid_module() {
        let module = naga::front::wgsl::parse_str(COMMON).expect("common.wgsl parses");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator.validate(&module).unwrap_or_else(|error| {
            panic!(
                "common.wgsl does not validate: {error} / {:?}",
                error.as_inner()
            )
        });
    }

    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum StructuralKind {
        Uniform,
        StorageRead,
        Texture,
        DepthTexture,
        Sampler,
    }

    fn structural(kind: BindingKind) -> StructuralKind {
        match kind {
            BindingKind::Uniform => StructuralKind::Uniform,
            BindingKind::StorageRead => StructuralKind::StorageRead,
            BindingKind::Texture
            | BindingKind::UnfilterableTexture
            | BindingKind::TextureArray
            | BindingKind::Texture3d
            | BindingKind::CubeTexture => StructuralKind::Texture,
            BindingKind::DepthTexture | BindingKind::DepthArray => StructuralKind::DepthTexture,
            BindingKind::FilteringSampler | BindingKind::NonFilteringSampler => {
                StructuralKind::Sampler
            }
        }
    }

    fn interface(def: &ShaderDef) -> BTreeSet<(u32, u32, StructuralKind)> {
        let text = source(def);
        let module = naga::front::wgsl::parse_str(&text)
            .unwrap_or_else(|error| panic!("{} does not parse: {error:?}", def.name));
        let mut bindings = BTreeSet::new();
        for (_, variable) in module.global_variables.iter() {
            let Some(binding) = variable.binding else {
                continue;
            };
            let ty = &module.types[variable.ty];
            let kind = match variable.space {
                naga::AddressSpace::Uniform => StructuralKind::Uniform,
                naga::AddressSpace::Storage { .. } => StructuralKind::StorageRead,
                naga::AddressSpace::Handle => match &ty.inner {
                    naga::TypeInner::Image {
                        class: naga::ImageClass::Depth { .. },
                        ..
                    } => StructuralKind::DepthTexture,
                    naga::TypeInner::Image { .. } => StructuralKind::Texture,
                    naga::TypeInner::Sampler { .. } => StructuralKind::Sampler,
                    other => panic!("{} has an unsupported binding type {other:?}", def.name),
                },
                other => panic!("{} has an unsupported address space {other:?}", def.name),
            };
            bindings.insert((binding.group, binding.binding, kind));
        }
        bindings
    }

    #[test]
    fn bind_group_layouts_match_shader_interfaces() {
        for def in SHADERS {
            let declared: BTreeSet<(u32, u32, StructuralKind)> = def
                .bindings
                .iter()
                .map(|binding| (binding.group, binding.binding, structural(binding.kind)))
                .collect();
            assert_eq!(
                declared,
                interface(def),
                "{} resource interface does not match its layout table",
                def.name
            );
        }
    }

    #[test]
    fn uniform_structs_match_the_wgsl_sizes() {
        assert_eq!(std::mem::size_of::<FrameUniforms>(), 672);
        assert_eq!(std::mem::size_of::<EffectUniforms>(), 160);
        assert_eq!(std::mem::size_of::<DrawUniforms>(), 208);
        assert_eq!(std::mem::size_of::<GrassUniforms>(), 64);
        assert_eq!(std::mem::size_of::<LightUniform>(), 112);
        assert_eq!(std::mem::size_of::<ShadowUniforms>(), 64);
        assert_eq!(std::mem::size_of::<BlurUniforms>(), 256);
        assert_eq!(std::mem::size_of::<BloomUniforms>(), 48);
        assert_eq!(std::mem::size_of::<CloudUniforms>(), 48);
        assert_eq!(std::mem::size_of::<FullscreenUniforms>(), 16);
        assert_eq!(std::mem::size_of::<SunRaysUniforms>(), 48);
        assert_eq!(std::mem::size_of::<HighlightDilateUniforms>(), 32);
        assert_eq!(std::mem::size_of::<HighlightCompositeUniforms>(), 48);
        assert_eq!(std::mem::size_of::<LocalShadowUniforms>(), 800);
        assert_eq!(std::mem::size_of::<LocalShadowBlurUniforms>(), 48);
        assert_eq!(std::mem::size_of::<TonemapUniforms>(), 64);
    }
}
