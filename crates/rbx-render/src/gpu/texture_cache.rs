//! GPU texture upload and the per-material bind groups.
//!
//! Images are keyed by the identity of their shared [`TextureData`] and by
//! their role's colour space: albedo and emissive maps are sRGB, while the
//! normal, roughness and metalness maps hold linear data. Bind groups are
//! cached by the set of images they bind, so a snapshot that carries the same
//! `Arc`s every frame does not rebuild them. Both caches are bounded and
//! clear at the limit.

use std::collections::HashMap;
use std::sync::Arc;

use crate::scene::TextureData;

/// The maximum number of cached entries in each table.
pub(crate) const CACHE_LIMIT: usize = 256;

/// One uploaded image and its view; the view keeps the texture alive.
#[derive(Debug)]
pub(crate) struct GpuImage {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl GpuImage {
    /// The default view of the uploaded image.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
}

/// The identity and colour space of one map role.
type ImageKey = (usize, bool);

/// A materials bind group is keyed by the five image identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialKey {
    base: ImageKey,
    normal: ImageKey,
    roughness: ImageKey,
    metalness: ImageKey,
    emissive: ImageKey,
}

/// An effects bind group is keyed by its base, detail and warp images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct EffectKey {
    base: ImageKey,
    detail: ImageKey,
    warp: ImageKey,
}

/// The texture cache owned by a renderer.
#[derive(Debug, Default)]
pub(crate) struct TextureCache {
    entries: HashMap<ImageKey, Arc<GpuImage>>,
    placeholders: HashMap<bool, Arc<GpuImage>>,
    materials: HashMap<MaterialKey, Arc<wgpu::BindGroup>>,
    effects: HashMap<EffectKey, Arc<wgpu::BindGroup>>,
}

impl TextureCache {
    /// The one-pixel white image in the requested colour space.
    pub fn placeholder(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        srgb: bool,
    ) -> Arc<GpuImage> {
        if let Some(placeholder) = self.placeholders.get(&srgb) {
            return Arc::clone(placeholder);
        }
        let data = TextureData {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        };
        let image = Arc::new(upload(device, queue, &data, srgb));
        self.placeholders.insert(srgb, Arc::clone(&image));
        image
    }

    /// Uploads and returns the image for `data`, or the requested placeholder.
    pub fn get(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: Option<&Arc<TextureData>>,
        srgb: bool,
    ) -> Arc<GpuImage> {
        let Some(data) = data else {
            return self.placeholder(device, queue, srgb);
        };
        let key = (Arc::as_ptr(data) as usize, srgb);
        if let Some(entry) = self.entries.get(&key) {
            return Arc::clone(entry);
        }
        if self.entries.len() >= CACHE_LIMIT {
            self.entries.clear();
        }
        let image = Arc::new(upload(device, queue, data, srgb));
        self.entries.insert(key, Arc::clone(&image));
        image
    }

    /// The bind group for one scene draw's SurfaceAppearance maps.
    #[allow(clippy::too_many_arguments)]
    pub fn material_bind_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        base: Option<&Arc<TextureData>>,
        normal: Option<&Arc<TextureData>>,
        roughness: Option<&Arc<TextureData>>,
        metalness: Option<&Arc<TextureData>>,
        emissive: Option<&Arc<TextureData>>,
    ) -> Arc<wgpu::BindGroup> {
        let key = MaterialKey {
            base: (base.map_or(0, |data| Arc::as_ptr(data) as usize), true),
            normal: (normal.map_or(0, |data| Arc::as_ptr(data) as usize), false),
            roughness: (
                roughness.map_or(0, |data| Arc::as_ptr(data) as usize),
                false,
            ),
            metalness: (
                metalness.map_or(0, |data| Arc::as_ptr(data) as usize),
                false,
            ),
            emissive: (emissive.map_or(0, |data| Arc::as_ptr(data) as usize), true),
        };
        if let Some(bind_group) = self.materials.get(&key) {
            return Arc::clone(bind_group);
        }
        if self.materials.len() >= CACHE_LIMIT {
            self.materials.clear();
        }
        // Colour maps stay UNORM: the reference material shaders decode
        // authored colours and colour maps with `(2 * colour)^2` themselves.
        let base = self.get(device, queue, base, false);
        let normal = self.get(device, queue, normal, false);
        let roughness = self.get(device, queue, roughness, false);
        let metalness = self.get(device, queue, metalness, false);
        let emissive = self.get(device, queue, emissive, false);
        let bind_group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render material"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(base.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normal.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(roughness.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(metalness.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(emissive.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        }));
        self.materials.insert(key, Arc::clone(&bind_group));
        bind_group
    }

    /// The bind group for one effects draw's base, detail and warp images.
    #[allow(clippy::too_many_arguments)]
    pub fn effect_bind_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        base_sampler: &wgpu::Sampler,
        detail_sampler: &wgpu::Sampler,
        warp_sampler: &wgpu::Sampler,
        base: Option<&Arc<TextureData>>,
        detail: Option<&Arc<TextureData>>,
        warp: Option<&Arc<TextureData>>,
    ) -> Arc<wgpu::BindGroup> {
        let key = EffectKey {
            base: (base.map_or(0, |data| Arc::as_ptr(data) as usize), true),
            detail: (detail.map_or(0, |data| Arc::as_ptr(data) as usize), true),
            warp: (warp.map_or(0, |data| Arc::as_ptr(data) as usize), true),
        };
        if let Some(bind_group) = self.effects.get(&key) {
            return Arc::clone(bind_group);
        }
        if self.effects.len() >= CACHE_LIMIT {
            self.effects.clear();
        }
        let base = self.get(device, queue, base, false);
        let detail = self.get(device, queue, detail, false);
        let warp = self.get(device, queue, warp, false);
        let bind_group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rbx-render effects textures"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(base.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(base_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(detail.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(detail_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(warp.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(warp_sampler),
                },
            ],
        }));
        self.effects.insert(key, Arc::clone(&bind_group));
        bind_group
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, data: &TextureData, srgb: bool) -> GpuImage {
    let size = wgpu::Extent3d {
        width: data.width.max(1),
        height: data.height.max(1),
        depth_or_array_layers: 1,
    };
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rbx-render texture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let bytes: &[u8] = if data.rgba.len() == (size.width as usize * size.height as usize * 4) {
        &data.rgba
    } else {
        &[255, 255, 255, 255]
    };
    let queue_texture = wgpu::TexelCopyTextureInfo {
        texture: &texture,
        mip_level: 0,
        origin: wgpu::Origin3d::ZERO,
        aspect: wgpu::TextureAspect::All,
    };
    queue.write_texture(
        queue_texture,
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * 4),
            rows_per_image: Some(size.height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuImage {
        _texture: texture,
        view,
    }
}
