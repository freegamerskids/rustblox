//! GPU texture upload for decoded albedo images.
//!
//! A texture is keyed by the identity of its shared [`TextureData`], so a
//! snapshot that carries the same `Arc` every frame does not re-upload the
//! pixels. The cache is bounded and clears at the limit, exactly like the mesh
//! cache.

use std::collections::HashMap;
use std::sync::Arc;

use crate::scene::TextureData;

/// The maximum number of cached textures.
pub(crate) const CACHE_LIMIT: usize = 256;

/// One uploaded texture and its bind group.
#[derive(Debug)]
pub(crate) struct GpuTexture {
    pub bind_group: wgpu::BindGroup,
}

/// The texture cache owned by a renderer.
#[derive(Debug, Default)]
pub(crate) struct TextureCache {
    entries: HashMap<usize, Arc<GpuTexture>>,
    placeholder: Option<Arc<GpuTexture>>,
}

impl TextureCache {
    /// The one-pixel opaque white texture used when a draw has no albedo map.
    pub fn placeholder(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) -> Arc<GpuTexture> {
        if let Some(placeholder) = &self.placeholder {
            return Arc::clone(placeholder);
        }
        let data = TextureData {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        };
        let texture = Arc::new(upload(device, queue, layout, sampler, &data));
        self.placeholder = Some(Arc::clone(&texture));
        texture
    }

    /// Uploads and returns the texture for `data`, or the placeholder.
    pub fn get(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        data: Option<&Arc<TextureData>>,
    ) -> Arc<GpuTexture> {
        let Some(data) = data else {
            return self.placeholder(device, queue, layout, sampler);
        };
        let key = Arc::as_ptr(data) as usize;
        if let Some(entry) = self.entries.get(&key) {
            return Arc::clone(entry);
        }
        if self.entries.len() >= CACHE_LIMIT {
            self.entries.clear();
        }
        let texture = Arc::new(upload(device, queue, layout, sampler, data));
        self.entries.insert(key, Arc::clone(&texture));
        texture
    }
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    data: &TextureData,
) -> GpuTexture {
    let size = wgpu::Extent3d {
        width: data.width.max(1),
        height: data.height.max(1),
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rbx-render albedo"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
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
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rbx-render albedo"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    let _ = view;
    GpuTexture { bind_group }
}
