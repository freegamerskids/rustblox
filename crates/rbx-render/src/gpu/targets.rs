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

/// The per-size render targets.
#[derive(Debug)]
pub(crate) struct Targets {
    pub width: u32,
    pub height: u32,
    pub scene: TextureWithView,
    pub depth: TextureWithView,
    pub a: TextureWithView,
    pub b: TextureWithView,
    pub bloom: TextureWithView,
    pub bloom_a: TextureWithView,
    pub bloom_b: TextureWithView,
    pub rays: TextureWithView,
    pub final_color: TextureWithView,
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
        Self {
            width,
            height,
            scene: hdr("rbx-render scene"),
            depth: create_texture(
                device,
                "rbx-render depth",
                width,
                height,
                super::pipelines::DEPTH_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            a: hdr("rbx-render post a"),
            b: hdr("rbx-render post b"),
            bloom: hdr("rbx-render bloom accumulation"),
            bloom_a: hdr("rbx-render bloom a"),
            bloom_b: hdr("rbx-render bloom b"),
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
        }
    }
}

/// The two samplers the backend uses.
#[derive(Debug)]
pub(crate) struct Samplers {
    pub color: wgpu::Sampler,
    pub depth: wgpu::Sampler,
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
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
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
            effects,
        }
    }
}

/// A 1x1 depth texture used when shadows are disabled.
pub(crate) fn placeholder_shadow(device: &wgpu::Device) -> TextureWithView {
    create_texture(
        device,
        "rbx-render shadow placeholder",
        1,
        1,
        super::pipelines::DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    )
}

/// A depth texture for the sun shadow map.
pub(crate) fn shadow_texture(device: &wgpu::Device, size: u32) -> TextureWithView {
    create_texture(
        device,
        "rbx-render sun shadow",
        size.max(1),
        size.max(1),
        super::pipelines::DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    )
}
