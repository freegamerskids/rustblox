//! Sky cubemap and celestial sprite uploads.
//!
//! The six `Sky` faces become one `Rgba8Unorm` cubemap in WebGPU's
//! `+X, -X, +Y, -Y, +Z, -Z` layer order. Sky images are stored gamma-2
//! encoded, like the reference sky shader's `(2 * colour)^2` decode, so the
//! texture remains a linear UNORM and the WGSL squares it.

use std::sync::Arc;

use crate::scene::{Sky, TextureData};

use super::texture_cache::{GpuImage, TextureCache};

/// The uploaded sky resources for the frame bind group.
#[derive(Debug)]
pub(crate) struct SkyTextures {
    cube: wgpu::TextureView,
    sun: Arc<GpuImage>,
    moon: Arc<GpuImage>,
    key: SkyKey,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SkyKey {
    faces: [usize; 6],
    sun: usize,
    moon: usize,
    present: bool,
}

impl SkyTextures {
    /// Allocates the placeholder cubemap and white sprites.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, textures: &mut TextureCache) -> Self {
        let sun = textures.placeholder(device, queue, false);
        let moon = textures.placeholder(device, queue, false);
        Self {
            cube: placeholder_cube(device),
            sun,
            moon,
            key: SkyKey::default(),
            generation: 0,
        }
    }

    /// Uploads a new sky when its image identities changed.
    ///
    /// A `None` sky, a sky with missing faces or a changed set of sprites
    /// rebuilds the resources; returning `true` tells the caller to recreate
    /// the frame bind group.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &mut TextureCache,
        sky: Option<&Sky>,
    ) -> bool {
        let key = sky.map_or(SkyKey::default(), |sky| SkyKey {
            faces: std::array::from_fn(|face| {
                sky.faces[face]
                    .as_ref()
                    .map_or(0, |face| Arc::as_ptr(face) as usize)
            }),
            sun: sky.sun.as_ref().map_or(0, |sun| Arc::as_ptr(sun) as usize),
            moon: sky
                .moon
                .as_ref()
                .map_or(0, |moon| Arc::as_ptr(moon) as usize),
            present: true,
        });
        if key == self.key {
            return false;
        }
        self.key = key;
        self.generation = self.generation.wrapping_add(1);
        let Some(sky) = sky else {
            self.cube = placeholder_cube(device);
            self.sun = textures.placeholder(device, queue, false);
            self.moon = textures.placeholder(device, queue, false);
            return true;
        };
        self.sun = textures.get(device, queue, sky.sun.as_ref(), false);
        self.moon = textures.get(device, queue, sky.moon.as_ref(), false);
        if sky.has_faces()
            && let Some(cube) = upload_cube(device, queue, &sky.faces)
        {
            self.cube = cube;
        } else {
            self.cube = placeholder_cube(device);
        }
        true
    }

    /// The cubemap view for the frame bind group.
    pub fn cube(&self) -> &wgpu::TextureView {
        &self.cube
    }

    /// The sun sprite view.
    pub fn sun(&self) -> &wgpu::TextureView {
        self.sun.view()
    }

    /// The moon sprite view.
    pub fn moon(&self) -> &wgpu::TextureView {
        self.moon.view()
    }

    /// A generation that changes whenever the resources are rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The environment cubemap view, for passes outside the frame group.
    pub fn cube_view(&self) -> &wgpu::TextureView {
        &self.cube
    }
}

fn placeholder_cube(device: &wgpu::Device) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rbx-render placeholder sky cube"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    cube_view(&texture)
}

fn cube_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}

fn upload_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    faces: &[Option<Arc<TextureData>>; 6],
) -> Option<wgpu::TextureView> {
    let size = faces
        .iter()
        .flatten()
        .map(|face| face.width)
        .max()?
        .clamp(1, 4096);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rbx-render sky cube"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (layer, face) in faces.iter().enumerate() {
        let Some(face) = face else {
            continue;
        };
        let pixels = if face.width == size && face.height == size {
            face.rgba.clone()
        } else {
            resize(face, size, size)
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
    }
    Some(cube_view(&texture))
}

/// Nearest-neighbour resize used only when a face's dimensions differ from
/// the cube size.
fn resize(data: &TextureData, width: u32, height: u32) -> Vec<u8> {
    let mut output = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        let source_y = (y * data.height / height).min(data.height - 1);
        for x in 0..width {
            let source_x = (x * data.width / width).min(data.width - 1);
            let source = ((source_y * data.width + source_x) * 4) as usize;
            let destination = ((y * width + x) * 4) as usize;
            output[destination..destination + 4].copy_from_slice(&data.rgba[source..source + 4]);
        }
    }
    output
}
