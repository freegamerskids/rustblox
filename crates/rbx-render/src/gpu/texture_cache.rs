//! GPU texture upload, the material texture arrays and the per-draw bind groups.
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

/// Material arrays are large (three roles × 64 layers × mip chain), so only
/// the newest few are retained while the asynchronous texture packs arrive.
const MATERIAL_ARRAY_LIMIT: usize = 4;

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

/// The identity, colour space and mip state of one uploaded image.
type ImageKey = (usize, bool, bool);

/// The identity and colour space of one map role.
type RoleKey = (usize, bool);

/// A materials bind group is keyed by the five image identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialKey {
    base: RoleKey,
    normal: RoleKey,
    roughness: RoleKey,
    metalness: RoleKey,
    emissive: RoleKey,
}

/// An effects bind group is keyed by its base, detail and warp images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct EffectKey {
    base: RoleKey,
    detail: RoleKey,
    warp: RoleKey,
}

/// The texture cache owned by a renderer.
#[derive(Debug, Default)]
pub(crate) struct TextureCache {
    entries: HashMap<ImageKey, Arc<GpuImage>>,
    placeholders: HashMap<bool, Arc<GpuImage>>,
    material_arrays: HashMap<(usize, bool), Arc<GpuImage>>,
    material_placeholder: Option<Arc<GpuImage>>,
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
        let key = (Arc::as_ptr(data) as usize, srgb, false);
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

    /// Uploads a material atlas as a 2D texture array, one 128×128 layer per
    /// material, with its own mip chain.
    ///
    /// Array layers keep mip generation inside one material; packing six
    /// materials into one mipmapped atlas lets distant samples blend across
    /// tile boundaries, which shows as banding on terrain.
    pub fn material_array(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: Option<&Arc<TextureData>>,
        srgb: bool,
    ) -> Arc<GpuImage> {
        let Some(data) = data else {
            return self.material_placeholder(device, queue, srgb);
        };
        let key = (Arc::as_ptr(data) as usize, srgb);
        if let Some(entry) = self.material_arrays.get(&key) {
            return Arc::clone(entry);
        }
        if self.material_arrays.len() >= MATERIAL_ARRAY_LIMIT {
            self.material_arrays.clear();
        }
        let image = Arc::new(upload_material_array(device, queue, data));
        self.material_arrays.insert(key, Arc::clone(&image));
        image
    }

    /// The white material-array stand-in used before the first atlas.
    pub fn material_placeholder(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        srgb: bool,
    ) -> Arc<GpuImage> {
        let _ = srgb;
        if let Some(placeholder) = &self.material_placeholder {
            return Arc::clone(placeholder);
        }
        const LAYERS: u32 = 64;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render material placeholder array"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: LAYERS,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        // Padded to the 256-byte staging pitch; one white texel per layer.
        let mut bytes = vec![0u8; 256 * LAYERS as usize];
        for layer in 0..LAYERS as usize {
            bytes[layer * 256..layer * 256 + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: LAYERS,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("rbx-render material placeholder array view"),
            format: None,
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            usage: None,
            swizzle: wgpu::TextureComponentSwizzle::default(),
            aspect: wgpu::TextureAspect::All,
            base_mip_level: 0,
            mip_level_count: None,
            base_array_layer: 0,
            array_layer_count: None,
        });
        let image = Arc::new(GpuImage {
            _texture: texture,
            view,
        });
        self.material_placeholder = Some(Arc::clone(&image));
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
    let width = data.width.max(1);
    let height = data.height.max(1);
    let size = wgpu::Extent3d {
        width,
        height,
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
    let bytes: &[u8] = if data.rgba.len() == (width as usize * height as usize * 4) {
        &data.rgba
    } else {
        &[255, 255, 255, 255]
    };
    let source_row = width as usize * 4;
    let padded_row = source_row.div_ceil(256) * 256;
    let mut padded = vec![0u8; padded_row * height as usize];
    if padded_row == source_row {
        padded.copy_from_slice(bytes);
    } else {
        for row in 0..height as usize {
            padded[row * padded_row..row * padded_row + source_row]
                .copy_from_slice(&bytes[row * source_row..(row + 1) * source_row]);
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &padded,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(padded_row as u32),
            rows_per_image: Some(height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuImage {
        _texture: texture,
        view,
    }
}

/// Box-filters one RGBA8 level to half size, rounding odd dimensions up.
fn downsample(bytes: &[u8], width: u32, height: u32) -> (Vec<u8>, u32, u32) {
    let next_width = (width / 2).max(1);
    let next_height = (height / 2).max(1);
    let mut output = vec![0u8; next_width as usize * next_height as usize * 4];
    for y in 0..next_height {
        for x in 0..next_width {
            let mut sums = [0u32; 4];
            let mut count = 0u32;
            for dy in 0..2 {
                let source_y = y * 2 + dy;
                if source_y >= height {
                    continue;
                }
                for dx in 0..2 {
                    let source_x = x * 2 + dx;
                    if source_x >= width {
                        continue;
                    }
                    let offset = ((source_y * width + source_x) * 4) as usize;
                    for channel in 0..4 {
                        sums[channel] += u32::from(bytes[offset + channel]);
                    }
                    count += 1;
                }
            }
            let destination = ((y * next_width + x) * 4) as usize;
            for channel in 0..4 {
                output[destination + channel] = ((sums[channel] + count / 2) / count.max(1)) as u8;
            }
        }
    }
    (output, next_width, next_height)
}

/// Uploads the 8×8 tile atlas as a 64-layer array, one mip chain per layer.
fn upload_material_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    data: &TextureData,
) -> GpuImage {
    use crate::material_texture::MATERIAL_TILE_SIZE;
    const LAYERS: u32 = 64;
    const MIPS: u32 = 8;
    let tile = MATERIAL_TILE_SIZE;
    let size = wgpu::Extent3d {
        width: tile,
        height: tile,
        depth_or_array_layers: LAYERS,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rbx-render material array"),
        size,
        mip_level_count: MIPS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut tile_bytes = vec![0u8; (tile * tile * 4) as usize];
    for layer in 0..LAYERS {
        let source_x = (layer % 8) * tile;
        let source_y = (layer / 8) * tile;
        for row in 0..tile {
            let source = ((source_y + row) * data.width + source_x) * 4;
            let destination = (row * tile * 4) as usize;
            if source as usize + (tile * 4) as usize <= data.rgba.len() {
                tile_bytes[destination..destination + (tile * 4) as usize].copy_from_slice(
                    &data.rgba[source as usize..source as usize + (tile * 4) as usize],
                );
            } else {
                tile_bytes[destination..destination + (tile * 4) as usize].fill(255);
            }
        }
        let mut width = tile;
        let mut height = tile;
        let mut bytes = tile_bytes.clone();
        for level in 0..MIPS {
            write_level(queue, &texture, layer, level, width, height, &bytes);
            if level + 1 < MIPS {
                let (next, next_width, next_height) = downsample(&bytes, width, height);
                bytes = next;
                width = next_width;
                height = next_height;
            }
        }
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("rbx-render material array view"),
        format: None,
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        usage: None,
        swizzle: wgpu::TextureComponentSwizzle::default(),
        aspect: wgpu::TextureAspect::All,
        base_mip_level: 0,
        mip_level_count: None,
        base_array_layer: 0,
        array_layer_count: None,
    });
    GpuImage {
        _texture: texture,
        view,
    }
}

/// Writes one layer/mip with the 256-byte staging pitch `write_texture`
/// requires.
fn write_level(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: u32,
    level: u32,
    width: u32,
    height: u32,
    bytes: &[u8],
) {
    let source_row = width as usize * 4;
    let padded_row = source_row.div_ceil(256) * 256;
    let mut padded = vec![0u8; padded_row * height as usize];
    if padded_row == source_row {
        padded.copy_from_slice(bytes);
    } else {
        for row in 0..height as usize {
            padded[row * padded_row..row * padded_row + source_row]
                .copy_from_slice(&bytes[row * source_row..(row + 1) * source_row]);
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: level,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &padded,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(padded_row as u32),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}
