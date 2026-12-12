//! Offscreen textures, samplers and the per-frame render targets.
//!
//! The backend renders into HDR `Rgba16Float` textures and a `Depth32Float`
//! buffer, then tonemaps into an `Rgba8Unorm` display texture. A host that
//! owns a window supplies its surface texture through
//! [`crate::gpu::GpuRenderer::render_to_surface`]; nothing here depends on a
//! surface.

/// A texture and its default view.
#[derive(Debug)]
pub(crate) struct TextureWithView {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

fn create_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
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
        mip_level_count: 1,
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

/// Number of bloom mip levels: the half-, quarter-, eighth- and
/// sixteenth-resolution levels of the reference's downsample pyramid.
pub(crate) const BLOOM_MIP_COUNT: usize = 4;

/// The per-size render targets.
#[derive(Debug)]
pub(crate) struct Targets {
    pub width: u32,
    pub height: u32,
    pub scene: TextureWithView,
    /// Half-resolution cloud radiance and coverage. The scene composite
    /// samples it with the reference's 3×3 tent, so the layer is softened by
    /// the upsample instead of ending on a full-resolution mask edge.
    pub clouds: TextureWithView,
    pub depth: TextureWithView,
    pub a: TextureWithView,
    pub b: TextureWithView,
    /// Bloom pyramid. Level 0 accumulates the final bloom at half resolution;
    /// levels 1.. are the quarter, eighth and sixteenth resolution mips.
    pub bloom_mips: [TextureWithView; BLOOM_MIP_COUNT],
    /// Half-resolution ping-pong pair for the bright pass and the separable
    /// Gaussian (the mip chain is built from the blurred bright level).
    pub bloom_scratch: [TextureWithView; 2],
    pub rays: TextureWithView,
    pub final_color: TextureWithView,
    pub highlight_mask: TextureWithView,
    pub highlight_dilated: TextureWithView,
    pub highlight_temp: TextureWithView,
}

impl Targets {
    /// Allocates the full target set for a size.
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let hdr_usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let hdr = |label: &str| {
            create_texture(
                device,
                label,
                width,
                height,
                super::pipelines::HDR_FORMAT,
                hdr_usage,
            )
        };
        let hdr_sized = |label: &str, level_width: u32, level_height: u32| {
            create_texture(
                device,
                label,
                level_width,
                level_height,
                super::pipelines::HDR_FORMAT,
                hdr_usage,
            )
        };
        let mip_size = |level: usize| {
            (
                (width >> (level + 1)).max(1),
                (height >> (level + 1)).max(1),
            )
        };
        let hdr_with = |label: &str, extra: wgpu::TextureUsages| {
            create_texture(
                device,
                label,
                width,
                height,
                super::pipelines::HDR_FORMAT,
                hdr_usage | extra,
            )
        };
        Self {
            width,
            height,
            // The glass pass reads the resolved scene, so the scene target is
            // copyable and the first post scratch target receives the copy.
            scene: hdr_with("rbx-render scene", wgpu::TextureUsages::COPY_SRC),
            clouds: create_texture(
                device,
                "rbx-render cloud layer",
                (width / 2).max(1),
                (height / 2).max(1),
                super::pipelines::HDR_FORMAT,
                hdr_usage,
            ),
            depth: create_texture(
                device,
                "rbx-render depth",
                width,
                height,
                super::pipelines::DEPTH_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            a: hdr_with("rbx-render post a", wgpu::TextureUsages::COPY_DST),
            b: hdr("rbx-render post b"),
            bloom_mips: std::array::from_fn(|level| {
                let (level_width, level_height) = mip_size(level);
                hdr_sized("rbx-render bloom mip", level_width, level_height)
            }),
            bloom_scratch: std::array::from_fn(|index| {
                let (level_width, level_height) = mip_size(0);
                hdr_sized(
                    if index == 0 {
                        "rbx-render bloom bright"
                    } else {
                        "rbx-render bloom blur"
                    },
                    level_width,
                    level_height,
                )
            }),
            rays: hdr("rbx-render sun rays"),
            final_color: create_texture(
                device,
                "rbx-render display",
                width,
                height,
                super::pipelines::FINAL_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            ),
            highlight_mask: create_texture(
                device,
                "rbx-render highlight mask",
                width,
                height,
                super::pipelines::HIGHLIGHT_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            highlight_dilated: create_texture(
                device,
                "rbx-render highlight dilated",
                width,
                height,
                super::pipelines::HIGHLIGHT_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            highlight_temp: create_texture(
                device,
                "rbx-render highlight temp",
                width,
                height,
                super::pipelines::HIGHLIGHT_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
        }
    }
}

/// The two samplers the backend uses.
#[derive(Debug)]
pub(crate) struct Samplers {
    pub color: wgpu::Sampler,
    pub depth: wgpu::Sampler,
    /// Nearest-clamped sampler for single-channel highlight masks: a mask
    /// texel is either inside or outside, and the outline ring must keep its
    /// authored opacity instead of fading out through bilinear taps.
    pub mask: wgpu::Sampler,
    /// Linear repeat sampler for beam, trail and particle textures.
    pub effects: wgpu::Sampler,
}

impl Samplers {
    /// Creates a linear-clamped colour sampler and a nearest-clamped depth
    /// sampler.
    pub fn new(device: &wgpu::Device) -> Self {
        let color = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render colour sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let depth = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render depth sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let mask = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render mask sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let effects = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rbx-render effects sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        Self {
            color,
            depth,
            mask,
            effects,
        }
    }
}

/// The sun shadow depth map and its transmittance companion.
#[derive(Debug)]
pub(crate) struct ShadowTargets {
    /// Depth written by every caster.
    pub depth: TextureWithView,
    /// R8 transmittance: 1 is fully lit, 0 fully opaque.
    pub transmittance: TextureWithView,
}

fn shadow_pair(device: &wgpu::Device, label: &str, size: u32) -> ShadowTargets {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    ShadowTargets {
        depth: create_texture(
            device,
            label,
            size.max(1),
            size.max(1),
            super::pipelines::DEPTH_FORMAT,
            usage,
        ),
        transmittance: create_texture(
            device,
            "rbx-render sun shadow transmittance",
            size.max(1),
            size.max(1),
            super::pipelines::HIGHLIGHT_FORMAT,
            usage,
        ),
    }
}

/// The 1x1 pair used when shadows are disabled.
pub(crate) fn placeholder_shadow(device: &wgpu::Device) -> ShadowTargets {
    shadow_pair(device, "rbx-render shadow placeholder", 1)
}

/// The sun shadow map pair at `size`.
pub(crate) fn shadow_texture(device: &wgpu::Device, size: u32) -> ShadowTargets {
    shadow_pair(device, "rbx-render sun shadow", size)
}
