//! GPU resources for the CPU-built lighting volumes: the light-grid 3D
//! texture and the froxel light-index buffers.
//!
//! The CPU side lives in [`crate::light_grid`]; this module only moves it onto
//! the device. A fixed 1×1×1 texture and zero-length lists stand in when the
//! feature is disabled, so the frame bind group never has to change shape.

use crate::light_grid::{FROXEL_COUNT, FROXEL_MAX_INDICES, FroxelClusters, LightGrid};
use half::f16;

/// The format of the packed light-grid volume: `rgb` local light, `a` skylight.
const LIGHT_GRID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Bytes in one RGBA16F texel.
const TEXEL_BYTES: usize = 8;

/// The GPU light-grid texture and its view.
#[derive(Debug)]
pub(crate) struct LightGridTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    dimensions: [u32; 3],
    generation: u64,
}

impl LightGridTexture {
    /// Creates the 1×1×1 placeholder.
    pub fn new(device: &wgpu::Device) -> Self {
        let (texture, view) = create_texture(device, [1, 1, 1]);
        Self {
            texture,
            view,
            dimensions: [1, 1, 1],
            generation: 1,
        }
    }

    /// The view sampled by the scene and terrain shaders.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The generation changes whenever the texture view is replaced.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Uploads a grid, reallocating the texture when its size changed.
    ///
    /// Returns whether the bind group must be rebuilt.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: Option<&LightGrid>,
    ) -> bool {
        let Some(grid) = grid else {
            return false;
        };
        let dimensions = grid.dimensions.map(|value| value.max(1));
        let mut recreated = false;
        if dimensions != self.dimensions {
            let (texture, view) = create_texture(device, dimensions);
            self.texture = texture;
            self.view = view;
            self.dimensions = dimensions;
            self.generation += 1;
            recreated = true;
        }
        let bytes = pack_grid(grid);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row_bytes(dimensions[0]) as u32),
                rows_per_image: Some(dimensions[1]),
            },
            wgpu::Extent3d {
                width: dimensions[0],
                height: dimensions[1],
                depth_or_array_layers: dimensions[2],
            },
        );
        recreated
    }
}

/// The storage buffers the froxel light lists are uploaded into.
#[derive(Debug)]
pub(crate) struct ClusterBuffers {
    /// `(start, count)` pairs, one per froxel.
    pub ranges: wgpu::Buffer,
    /// Light indices, grouped by froxel.
    pub indices: wgpu::Buffer,
    /// Whether the last upload contained lists.
    has_clusters: bool,
    generation: u64,
}

impl ClusterBuffers {
    /// Creates zeroed buffers sized for a full partition.
    pub fn new(device: &wgpu::Device) -> Self {
        let ranges = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render froxel ranges"),
            size: (FROXEL_COUNT * std::mem::size_of::<[u32; 2]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render froxel light indices"),
            size: (FROXEL_MAX_INDICES * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            ranges,
            indices,
            has_clusters: false,
            generation: 0,
        }
    }

    /// The generation changes when the lists toggle between empty and filled.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Uploads one frame's lists.
    pub fn upload(&mut self, queue: &wgpu::Queue, clusters: Option<&FroxelClusters>) {
        let Some(clusters) = clusters else {
            if self.has_clusters {
                self.has_clusters = false;
                self.generation += 1;
            }
            return;
        };
        let mut ranges = Vec::with_capacity(clusters.ranges.len());
        for range in &clusters.ranges {
            ranges.push([range.start, range.count]);
        }
        if ranges.is_empty() {
            return;
        }
        queue.write_buffer(&self.ranges, 0, bytemuck::cast_slice(&ranges));
        if !clusters.indices.is_empty() {
            queue.write_buffer(&self.indices, 0, bytemuck::cast_slice(&clusters.indices));
        }
        if !self.has_clusters {
            self.has_clusters = true;
            self.generation += 1;
        }
    }
}

/// Every GPU resource behind the CPU lighting volumes.
#[derive(Debug)]
pub(crate) struct Volumes {
    /// The packed light-grid volume.
    pub light_grid: LightGridTexture,
    /// The froxel light-index lists.
    pub clusters: ClusterBuffers,
}

impl Volumes {
    /// Creates the placeholder resources.
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            light_grid: LightGridTexture::new(device),
            clusters: ClusterBuffers::new(device),
        }
    }

    /// The bind-group generation for both resources.
    pub fn generation(&self) -> u64 {
        self.light_grid.generation() ^ (self.clusters.generation() << 32)
    }
}

fn create_texture(
    device: &wgpu::Device,
    dimensions: [u32; 3],
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rbx-render light grid"),
        size: wgpu::Extent3d {
            width: dimensions[0],
            height: dimensions[1],
            depth_or_array_layers: dimensions[2],
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: LIGHT_GRID_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn padded_row_bytes(width: u32) -> usize {
    let row = width as usize * TEXEL_BYTES;
    row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize
}

/// Packs the grid into RGBA16F rows padded for a texture upload.
fn pack_grid(grid: &LightGrid) -> Vec<u8> {
    let [dx, dy, dz] = grid.dimensions.map(|value| value.max(1));
    let row_bytes = padded_row_bytes(dx);
    let mut bytes = vec![0_u8; row_bytes * dy as usize * dz as usize];
    for z in 0..dz {
        for y in 0..dy {
            let row = (z as usize * dy as usize + y as usize) * row_bytes;
            for x in 0..dx {
                let index = x as usize + dx as usize * (y as usize + dy as usize * z as usize);
                let value = grid
                    .cells
                    .get(index)
                    .copied()
                    .unwrap_or(crate::LightGridSample::OUTSIDE);
                let offset = row + x as usize * TEXEL_BYTES;
                let channels = [
                    to_half(value.local_light.r),
                    to_half(value.local_light.g),
                    to_half(value.local_light.b),
                    to_half(value.skylight.clamp(0.0, 1.0)),
                ];
                for (channel, half) in channels.iter().enumerate() {
                    bytes[offset + channel * 2..offset + channel * 2 + 2]
                        .copy_from_slice(&half.to_le_bytes());
                }
            }
        }
    }
    bytes
}

fn to_half(value: f32) -> f16 {
    if value.is_finite() {
        f16::from_f32(value.clamp(-65_504.0, 65_504.0))
    } else {
        f16::from_f32(0.0)
    }
}

/// Creates one static buffer-sized list for tests that inspect packing.
#[cfg(test)]
mod tests {
    use super::{LightGrid, pack_grid, padded_row_bytes};
    use crate::LightGridSample;
    use rbx_math::{Color3, Vector3};

    #[test]
    fn grid_packing_is_padded_and_channel_ordered() {
        let grid = LightGrid {
            origin: Vector3::ZERO,
            cell_size: 4.0,
            dimensions: [2, 1, 1],
            cells: vec![
                LightGridSample {
                    local_light: Color3::new(1.0, 0.5, 0.25),
                    skylight: 0.75,
                },
                LightGridSample {
                    local_light: Color3::new(0.0, 0.0, 1.0),
                    skylight: 1.0,
                },
            ],
            local_light_bounce: 0.5,
            sample_offset: 6.0,
        };
        let bytes = pack_grid(&grid);
        assert_eq!(bytes.len(), padded_row_bytes(2));
        assert_eq!(&bytes[0..2], &half::f16::from_f32(1.0).to_le_bytes());
        assert_eq!(&bytes[2..4], &half::f16::from_f32(0.5).to_le_bytes());
        assert_eq!(&bytes[6..8], &half::f16::from_f32(0.75).to_le_bytes());
        assert_eq!(&bytes[8..10], &half::f16::from_f32(0.0).to_le_bytes());
        assert_eq!(&bytes[14..16], &half::f16::from_f32(1.0).to_le_bytes());
    }
}
