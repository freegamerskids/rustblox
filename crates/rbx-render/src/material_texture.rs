//! Deterministic material texture atlases.
//!
//! The official client ships per-material maps under
//! `PlatformContent/pc/textures/<material>/` (diffuse, normal, specular). The
//! host loads them at runtime when the content packages provide them and
//! calls [`MaterialTextures::set_tile`]; when a map is absent this module
//! generates a deterministic tile of the same material family, so a stock
//! install still renders textured surfaces without shipping any asset bytes.
//!
//! One atlas holds every material's diffuse map, one its tangent-space normal
//! map and one its ORM mask (`R` specular tint, `G` roughness, `B` metalness).
//! The GPU splits each atlas into one 128×128 layer per material so mip levels
//! stay inside a material; the tile size and grid are fixed constants shared
//! with the WGSL shaders.

use std::sync::Arc;

use crate::material::Material;
use crate::scene::TextureData;

/// Side length of one material tile inside an atlas, in pixels.
pub const MATERIAL_TILE_SIZE: u32 = 128;
/// Number of material tiles across an atlas.
pub const MATERIAL_ATLAS_COLUMNS: u32 = 8;
/// Number of material tiles down an atlas.
pub const MATERIAL_ATLAS_ROWS: u32 = 8;

const ATLAS_WIDTH: u32 = MATERIAL_TILE_SIZE * MATERIAL_ATLAS_COLUMNS;
const ATLAS_HEIGHT: u32 = MATERIAL_TILE_SIZE * MATERIAL_ATLAS_ROWS;

/// The diffuse, normal and specular atlases shared by a frame.
///
/// All three images have the same dimensions and tile grid; a material's tile
/// is selected by [`crate::material::Material::atlas_index`]. The atlas is
/// immutable once shared through a render snapshot.
#[derive(Debug, Clone)]
pub struct MaterialTextures {
    diffuse: Arc<TextureData>,
    normal: Arc<TextureData>,
    specular: Arc<TextureData>,
    terrain: crate::terrain_material::TerrainDetailMaps,
}

impl PartialEq for MaterialTextures {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.diffuse, &other.diffuse)
    }
}

impl Default for MaterialTextures {
    fn default() -> Self {
        Self::procedural()
    }
}

impl MaterialTextures {
    /// The deterministic fallback atlas for every material.
    pub fn procedural() -> Self {
        let mut diffuse = vec![0u8; (ATLAS_WIDTH * ATLAS_HEIGHT * 4) as usize];
        let mut normal = vec![0u8; diffuse.len()];
        let mut specular = vec![0u8; diffuse.len()];
        for material in Material::ALL {
            let recipe = recipe(material);
            let layer = material.atlas_index();
            let origin = tile_origin(layer);
            let mut height = vec![0.0f32; (MATERIAL_TILE_SIZE * MATERIAL_TILE_SIZE) as usize];
            for y in 0..MATERIAL_TILE_SIZE {
                for x in 0..MATERIAL_TILE_SIZE {
                    let u = x as f32 / MATERIAL_TILE_SIZE as f32;
                    let v = y as f32 / MATERIAL_TILE_SIZE as f32;
                    height[(y * MATERIAL_TILE_SIZE + x) as usize] = (recipe.height)(material, u, v);
                }
            }
            for y in 0..MATERIAL_TILE_SIZE {
                for x in 0..MATERIAL_TILE_SIZE {
                    let index = (y * MATERIAL_TILE_SIZE + x) as usize;
                    let h = height[index];
                    let value = (h.clamp(0.0, 1.0) * 255.0).round() as u8;
                    let destination = (((origin.1 + y) * ATLAS_WIDTH + origin.0 + x) * 4) as usize;
                    diffuse[destination..destination + 4]
                        .copy_from_slice(&[value, value, value, 255]);
                    let left = height[(y * MATERIAL_TILE_SIZE
                        + (x + MATERIAL_TILE_SIZE - 1) % MATERIAL_TILE_SIZE)
                        as usize];
                    let right =
                        height[(y * MATERIAL_TILE_SIZE + (x + 1) % MATERIAL_TILE_SIZE) as usize];
                    let up = height[(((y + MATERIAL_TILE_SIZE - 1) % MATERIAL_TILE_SIZE)
                        * MATERIAL_TILE_SIZE
                        + x) as usize];
                    let down =
                        height[(((y + 1) % MATERIAL_TILE_SIZE) * MATERIAL_TILE_SIZE + x) as usize];
                    // Height differences are in tile UV units; scaling by the
                    // tile size here would turn every fine grain into a
                    // near-horizontal normal. Keep the slope modest.
                    let strength = recipe.normal_strength * 2.0;
                    let nx = (left - right) * strength;
                    let ny = (up - down) * strength;
                    let length = (nx * nx + ny * ny + 1.0).sqrt();
                    normal[destination] = (((nx / length) * 0.5 + 0.5) * 255.0).round() as u8;
                    normal[destination + 1] = (((ny / length) * 0.5 + 0.5) * 255.0).round() as u8;
                    normal[destination + 2] = (((1.0 / length) * 0.5 + 0.5) * 255.0).round() as u8;
                    normal[destination + 3] = 255;
                    let spec =
                        (recipe.specular + recipe.specular_contrast * (h - 0.5)).clamp(0.0, 1.0);
                    let spec = (spec * 255.0).round() as u8;
                    // The shader applies the reference roughness-map remap
                    // (`0.089 + 0.911 * g`) to every ORM tile, so encode the
                    // inverse for the material baseline.
                    let properties = material.properties();
                    let roughness = ((properties.roughness - 0.089) / 0.911).clamp(0.0, 1.0);
                    specular[destination..destination + 4].copy_from_slice(&[
                        spec,
                        (roughness * 255.0).round() as u8,
                        (properties.metalness * 255.0).round() as u8,
                        255,
                    ]);
                }
            }
        }
        Self {
            diffuse: Arc::new(TextureData::new(ATLAS_WIDTH, ATLAS_HEIGHT, diffuse).expect("atlas")),
            normal: Arc::new(TextureData::new(ATLAS_WIDTH, ATLAS_HEIGHT, normal).expect("atlas")),
            specular: Arc::new(
                TextureData::new(ATLAS_WIDTH, ATLAS_HEIGHT, specular).expect("atlas"),
            ),
            terrain: crate::terrain_material::TerrainDetailMaps::new(),
        }
    }

    /// Replaces one material's tiles with official maps.
    ///
    /// Images are resampled to the tile size; `None` keeps the generated
    /// fallback for that role. The matrices are stored row-major in the
    /// atlas, so callers can pass the decoded `.dds` maps unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn set_tile(
        &mut self,
        material: Material,
        diffuse: Option<&TextureData>,
        normal: Option<&TextureData>,
        specular: Option<&TextureData>,
        roughness: Option<&TextureData>,
        metalness: Option<&TextureData>,
    ) {
        let origin = tile_origin(material.atlas_index());
        if let Some(diffuse) = diffuse {
            let pixels = resample(diffuse, MATERIAL_TILE_SIZE, MATERIAL_TILE_SIZE);
            self.blit(0, origin, &pixels);
        }
        if let Some(normal) = normal {
            let pixels = resample(normal, MATERIAL_TILE_SIZE, MATERIAL_TILE_SIZE);
            self.blit(1, origin, &pixels);
        }
        if let Some(specular) = specular {
            let pixels = resample(specular, MATERIAL_TILE_SIZE, MATERIAL_TILE_SIZE);
            self.blit(2, origin, &pixels);
        }
        if roughness.is_some() || metalness.is_some() {
            let mut orm = self.tile(2, origin);
            if let Some(roughness) = roughness {
                blend_channel(&mut orm, roughness, 1);
            }
            if let Some(metalness) = metalness {
                blend_channel(&mut orm, metalness, 2);
            }
            self.blit(2, origin, &orm);
        }
    }

    /// A copy of one role's tile pixels.
    fn tile(&self, role: usize, origin: (u32, u32)) -> Vec<u8> {
        let atlas = self.image(role);
        let stride = MATERIAL_TILE_SIZE as usize * 4;
        let mut tile = vec![0u8; stride * MATERIAL_TILE_SIZE as usize];
        for row in 0..MATERIAL_TILE_SIZE as usize {
            let source = ((origin.1 as usize + row) * atlas.width as usize + origin.0 as usize) * 4;
            tile[row * stride..(row + 1) * stride]
                .copy_from_slice(&atlas.rgba[source..source + stride]);
        }
        tile
    }

    fn blit(&mut self, role: usize, origin: (u32, u32), pixels: &[u8]) {
        let atlas = match role {
            0 => Arc::make_mut(&mut self.diffuse),
            1 => Arc::make_mut(&mut self.normal),
            _ => Arc::make_mut(&mut self.specular),
        };
        let stride = MATERIAL_TILE_SIZE as usize * 4;
        for row in 0..MATERIAL_TILE_SIZE as usize {
            let destination =
                ((origin.1 as usize + row) * ATLAS_WIDTH as usize + origin.0 as usize) * 4;
            atlas.rgba[destination..destination + stride]
                .copy_from_slice(&pixels[row * stride..(row + 1) * stride]);
        }
    }

    /// Replaces one terrain material's map for one projection.
    ///
    /// The first map for an axis seeds that axis atlas from the current
    /// diffuse atlas, so every other material keeps its ordinary tile for that
    /// projection. Maps for materials outside
    /// [`crate::terrain_material::TERRAIN_MATERIALS`] are still stored; the
    /// shader only projects that set.
    pub fn set_terrain_tile(
        &mut self,
        material: Material,
        axis: crate::terrain_material::TerrainAxis,
        map: &TextureData,
    ) {
        let base = Arc::clone(&self.diffuse);
        self.terrain.set_tile(material, axis, map, &base);
    }

    /// The loaded terrain top/side/bottom maps.
    pub fn terrain(&self) -> &crate::terrain_material::TerrainDetailMaps {
        &self.terrain
    }

    /// The diffuse atlas.
    pub fn diffuse(&self) -> &Arc<TextureData> {
        &self.diffuse
    }

    /// The tangent-space normal atlas.
    pub fn normal(&self) -> &Arc<TextureData> {
        &self.normal
    }

    /// The specular mask atlas.
    pub fn specular(&self) -> &Arc<TextureData> {
        &self.specular
    }

    /// The image data of one role, for tests and host tooling.
    pub fn image(&self, role: usize) -> &Arc<TextureData> {
        match role {
            1 => &self.normal,
            2 => &self.specular,
            _ => &self.diffuse,
        }
    }
}

fn tile_origin(layer: u32) -> (u32, u32) {
    (
        (layer % MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
        (layer / MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
    )
}

/// Resamples an image to one material tile, for the terrain detail maps.
pub(crate) fn resample_tile(data: &TextureData) -> Vec<u8> {
    resample(data, MATERIAL_TILE_SIZE, MATERIAL_TILE_SIZE)
}

/// Bilinear upscale or box-filter downscale to a square tile.
fn resample(data: &TextureData, width: u32, height: u32) -> Vec<u8> {
    let mut output = vec![0u8; (width * height * 4) as usize];
    let scale_x = data.width as f32 / width as f32;
    let scale_y = data.height as f32 / height as f32;
    if scale_x >= 1.0 || scale_y >= 1.0 {
        for y in 0..height {
            let start_y = (y as f32 * scale_y) as u32;
            let end_y = (((y + 1) as f32 * scale_y).ceil() as u32).min(data.height);
            for x in 0..width {
                let start_x = (x as f32 * scale_x) as u32;
                let end_x = (((x + 1) as f32 * scale_x).ceil() as u32).min(data.width);
                let mut sum = [0u32; 4];
                let mut count = 0u32;
                for sy in start_y..end_y.max(start_y + 1).min(data.height) {
                    for sx in start_x..end_x.max(start_x + 1).min(data.width) {
                        let source = ((sy * data.width + sx) * 4) as usize;
                        for channel in 0..4 {
                            sum[channel] += u32::from(data.rgba[source + channel]);
                        }
                        count += 1;
                    }
                }
                let destination = ((y * width + x) * 4) as usize;
                for (channel, value) in sum.iter().enumerate() {
                    output[destination + channel] = (value / count.max(1)).min(255) as u8;
                }
            }
        }
        return output;
    }
    for y in 0..height {
        let source_y = y as f32 * scale_y;
        let y0 = source_y.floor() as u32;
        let y1 = (y0 + 1).min(data.height - 1);
        let fy = source_y - y0 as f32;
        for x in 0..width {
            let source_x = x as f32 * scale_x;
            let x0 = source_x.floor() as u32;
            let x1 = (x0 + 1).min(data.width - 1);
            let fx = source_x - x0 as f32;
            let destination = ((y * width + x) * 4) as usize;
            for channel in 0..4 {
                let a = f32::from(data.rgba[((y0 * data.width + x0) * 4) as usize + channel]);
                let b = f32::from(data.rgba[((y0 * data.width + x1) * 4) as usize + channel]);
                let c = f32::from(data.rgba[((y1 * data.width + x0) * 4) as usize + channel]);
                let d = f32::from(data.rgba[((y1 * data.width + x1) * 4) as usize + channel]);
                let value = (a * (1.0 - fx) + b * fx) * (1.0 - fy) + (c * (1.0 - fx) + d * fx) * fy;
                output[destination + channel] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    output
}

/// Writes one resampled map's red channel into an ORM tile channel.
fn blend_channel(tile: &mut [u8], map: &TextureData, channel: usize) {
    let pixels = resample(map, MATERIAL_TILE_SIZE, MATERIAL_TILE_SIZE);
    for index in 0..(MATERIAL_TILE_SIZE * MATERIAL_TILE_SIZE) as usize {
        tile[index * 4 + channel] = pixels[index * 4];
    }
}

/// One material's generated appearance.
struct Recipe {
    height: fn(Material, f32, f32) -> f32,
    normal_strength: f32,
    specular: f32,
    specular_contrast: f32,
}

const fn flat(material: Material, _u: f32, _v: f32) -> f32 {
    let _ = material;
    1.0
}

fn recipe(material: Material) -> Recipe {
    match material {
        Material::Plastic => Recipe {
            height: plastic,
            normal_strength: 0.35,
            specular: 0.55,
            specular_contrast: 0.2,
        },
        Material::SmoothPlastic | Material::Neon | Material::Glass | Material::ForceField => {
            Recipe {
                height: flat,
                normal_strength: 0.0,
                specular: 0.5,
                specular_contrast: 0.0,
            }
        }
        Material::Wood => Recipe {
            height: wood,
            normal_strength: 1.6,
            specular: 0.45,
            specular_contrast: 0.15,
        },
        Material::WoodPlanks => Recipe {
            height: wood_planks,
            normal_strength: 2.2,
            specular: 0.42,
            specular_contrast: 0.15,
        },
        Material::Marble => Recipe {
            height: marble,
            normal_strength: 0.6,
            specular: 0.6,
            specular_contrast: 0.2,
        },
        Material::Basalt => Recipe {
            height: basalt,
            normal_strength: 1.8,
            specular: 0.35,
            specular_contrast: 0.1,
        },
        Material::Slate => Recipe {
            height: slate,
            normal_strength: 2.4,
            specular: 0.4,
            specular_contrast: 0.15,
        },
        Material::CrackedLava => Recipe {
            height: cracked_lava,
            normal_strength: 2.4,
            specular: 0.25,
            specular_contrast: 0.1,
        },
        Material::Concrete => Recipe {
            height: concrete,
            normal_strength: 1.3,
            specular: 0.35,
            specular_contrast: 0.1,
        },
        Material::Limestone => Recipe {
            height: limestone,
            normal_strength: 1.2,
            specular: 0.32,
            specular_contrast: 0.1,
        },
        Material::Granite => Recipe {
            height: granite,
            normal_strength: 1.0,
            specular: 0.4,
            specular_contrast: 0.15,
        },
        Material::Pavement => Recipe {
            height: pavement,
            normal_strength: 2.0,
            specular: 0.3,
            specular_contrast: 0.1,
        },
        Material::Brick => Recipe {
            height: brick,
            normal_strength: 2.8,
            specular: 0.35,
            specular_contrast: 0.15,
        },
        Material::Pebble => Recipe {
            height: pebble,
            normal_strength: 2.2,
            specular: 0.3,
            specular_contrast: 0.1,
        },
        Material::Cobblestone => Recipe {
            height: cobblestone,
            normal_strength: 2.6,
            specular: 0.3,
            specular_contrast: 0.1,
        },
        Material::Rock => Recipe {
            height: rock,
            normal_strength: 2.0,
            specular: 0.3,
            specular_contrast: 0.1,
        },
        Material::Sandstone => Recipe {
            height: sandstone,
            normal_strength: 1.4,
            specular: 0.3,
            specular_contrast: 0.1,
        },
        Material::CorrodedMetal => Recipe {
            height: corroded_metal,
            normal_strength: 1.6,
            specular: 0.7,
            specular_contrast: 0.2,
        },
        Material::DiamondPlate => Recipe {
            height: diamond_plate,
            normal_strength: 3.0,
            specular: 0.85,
            specular_contrast: 0.1,
        },
        Material::Foil => Recipe {
            height: foil,
            normal_strength: 0.5,
            specular: 0.9,
            specular_contrast: 0.05,
        },
        Material::Metal => Recipe {
            height: metal,
            normal_strength: 0.6,
            specular: 0.85,
            specular_contrast: 0.1,
        },
        Material::Grass => Recipe {
            height: grass,
            normal_strength: 1.2,
            specular: 0.25,
            specular_contrast: 0.1,
        },
        Material::LeafyGrass => Recipe {
            height: leafy_grass,
            normal_strength: 1.4,
            specular: 0.25,
            specular_contrast: 0.1,
        },
        Material::Sand => Recipe {
            height: sand,
            normal_strength: 0.8,
            specular: 0.25,
            specular_contrast: 0.08,
        },
        Material::Fabric | Material::Carpet => Recipe {
            height: fabric,
            normal_strength: 1.4,
            specular: 0.2,
            specular_contrast: 0.08,
        },
        Material::Snow => Recipe {
            height: snow,
            normal_strength: 0.7,
            specular: 0.4,
            specular_contrast: 0.1,
        },
        Material::Mud | Material::Ground => Recipe {
            height: ground,
            normal_strength: 1.2,
            specular: 0.2,
            specular_contrast: 0.08,
        },
        Material::Asphalt => Recipe {
            height: asphalt,
            normal_strength: 1.0,
            specular: 0.25,
            specular_contrast: 0.08,
        },
        Material::Salt => Recipe {
            height: salt,
            normal_strength: 1.0,
            specular: 0.35,
            specular_contrast: 0.1,
        },
        Material::Ice => Recipe {
            height: ice,
            normal_strength: 1.0,
            specular: 0.9,
            specular_contrast: 0.1,
        },
        Material::Glacier => Recipe {
            height: ice,
            normal_strength: 1.4,
            specular: 0.85,
            specular_contrast: 0.1,
        },
        Material::Water => Recipe {
            height: water,
            normal_strength: 3.0,
            specular: 1.0,
            specular_contrast: 0.0,
        },
        Material::Air => Recipe {
            height: flat,
            normal_strength: 0.0,
            specular: 0.5,
            specular_contrast: 0.0,
        },
        Material::Cardboard => Recipe {
            height: cardboard,
            normal_strength: 1.2,
            specular: 0.2,
            specular_contrast: 0.08,
        },
        Material::CeramicTiles => Recipe {
            height: ceramic_tiles,
            normal_strength: 2.0,
            specular: 0.6,
            specular_contrast: 0.15,
        },
        Material::ClayRoofTiles => Recipe {
            height: clay_roof_tiles,
            normal_strength: 2.4,
            specular: 0.4,
            specular_contrast: 0.12,
        },
        Material::RoofShingles => Recipe {
            height: roof_shingles,
            normal_strength: 2.2,
            specular: 0.35,
            specular_contrast: 0.1,
        },
        Material::Leather => Recipe {
            height: leather,
            normal_strength: 1.6,
            specular: 0.35,
            specular_contrast: 0.1,
        },
        Material::Plaster => Recipe {
            height: plaster,
            normal_strength: 0.8,
            specular: 0.4,
            specular_contrast: 0.1,
        },
        Material::Rubber => Recipe {
            height: rubber,
            normal_strength: 0.8,
            specular: 0.2,
            specular_contrast: 0.05,
        },
    }
}

// ---------------------------------------------------------------------------
// Deterministic pattern functions. Coordinates are in `[0, 1)` and every
// pattern wraps at the tile edge so atlas sampling has no seam.
// ---------------------------------------------------------------------------

fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut value = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA77))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE3D));
    value ^= value >> 15;
    value = value.wrapping_mul(0x2545_F491);
    value ^= value >> 13;
    (value & 0xFFFF) as f32 / 65535.0
}

fn wrap(value: i32, period: i32) -> i32 {
    value.rem_euclid(period)
}

/// Tileable value noise at `frequency` cells per tile.
fn noise(u: f32, v: f32, frequency: i32, seed: u32) -> f32 {
    let x = u * frequency as f32;
    let y = v * frequency as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let sample = |dx: i32, dy: i32| {
        hash(
            wrap(x0 + dx, frequency) as u32,
            wrap(y0 + dy, frequency) as u32,
            seed,
        )
    };
    let top = sample(0, 0) * (1.0 - sx) + sample(1, 0) * sx;
    let bottom = sample(0, 1) * (1.0 - sx) + sample(1, 1) * sx;
    top * (1.0 - sy) + bottom * sy
}

fn fbm(u: f32, v: f32, base: i32, octaves: u32, seed: u32) -> f32 {
    let mut total = 0.0;
    let mut amplitude = 1.0;
    let mut frequency = base;
    let mut sum = 0.0;
    for octave in 0..octaves {
        total += noise(u, v, frequency, seed.wrapping_add(octave * 17)) * amplitude;
        sum += amplitude;
        amplitude *= 0.5;
        frequency *= 2;
    }
    total / sum
}

fn cell(u: f32, v: f32, frequency: i32) -> (f32, f32, f32) {
    let x = u * frequency as f32;
    let y = v * frequency as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let mut best = f32::MAX;
    let mut second = f32::MAX;
    let mut id = 0.0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = wrap(x0 + dx, frequency) as u32;
            let cy = wrap(y0 + dy, frequency) as u32;
            let jx = hash(cx, cy, 7) * 0.8 + 0.1;
            let jy = hash(cx, cy, 11) * 0.8 + 0.1;
            let ox = (x0 + dx) as f32 + jx;
            let oy = (y0 + dy) as f32 + jy;
            let distance = (x - ox).hypot(y - oy);
            if distance < best {
                second = best;
                best = distance;
                id = hash(cx, cy, 13);
            } else if distance < second {
                second = distance;
            }
        }
    }
    (best, second, id)
}

fn plastic(_material: Material, u: f32, v: f32) -> f32 {
    0.985 + 0.015 * fbm(u, v, 8, 3, 101)
}

fn brick(_m: Material, u: f32, v: f32) -> f32 {
    let rows = 8.0;
    let bricks = 4.0;
    let row = (v * rows).floor();
    let offset = if row as i32 % 2 == 0 { 0.0 } else { 0.5 };
    let bx = (u * bricks + offset).fract();
    let by = (v * rows).fract();
    let mortar = bx < 0.035 || by < 0.12;
    let identity = row as i32 * 4 + (u * bricks + offset).floor() as i32;
    let shade = 0.72 + 0.16 * hash(identity as u32 % 17, row as u32 % 13, 23);
    let grain = 0.92 + 0.12 * fbm(u, v, 32, 2, 29);
    if mortar {
        0.48 + 0.06 * grain
    } else {
        shade * grain
    }
}

fn grass(_m: Material, u: f32, v: f32) -> f32 {
    // Dense isotropic blades: an anisotropic stripe pattern here reads as
    // horizontal bands once minified on a terrain slope.
    let blades = noise(u, v, 64, 31);
    let fine = noise(u, v, 96, 37);
    let clump = fbm(u, v, 16, 3, 91);
    (0.5 + 0.28 * (clump - 0.5) + 0.22 * (blades - 0.5) + 0.12 * (fine - 0.5)).clamp(0.0, 1.0)
}

fn leafy_grass(m: Material, u: f32, v: f32) -> f32 {
    let base = grass(m, u, v);
    let leaf = noise(u, v, 48, 41);
    (base + 0.12 * (leaf - 0.5)).clamp(0.0, 1.0)
}

fn wood(_m: Material, u: f32, v: f32) -> f32 {
    let warp = fbm(u, v, 4, 3, 43) * 6.0;
    let grain = 0.5 + 0.5 * (u * 72.0 + warp).sin();
    let rings = 0.55 + 0.45 * (u * 18.0 + warp * 0.5).sin().abs();
    0.62 + 0.22 * grain * rings + 0.1 * fbm(u, v, 96, 2, 47)
}

fn wood_planks(_m: Material, u: f32, v: f32) -> f32 {
    let planks = 4.0;
    let py = (v * planks).fract();
    let seam = py < 0.06;
    let warp = fbm(u, v, 4, 3, 43) * 6.0;
    let grain = 0.5 + 0.5 * (u * 60.0 + warp).sin();
    let shade = 0.68 + 0.12 * hash(((v * planks).floor() as u32) % 9, 3, 53);
    if seam {
        0.45
    } else {
        shade + 0.18 * grain + 0.08 * fbm(u, v, 64, 2, 59)
    }
}

fn slate(_m: Material, u: f32, v: f32) -> f32 {
    let rows = 6.0;
    let row = (v * rows).floor();
    let offset = if row as i32 % 2 == 0 { 0.0 } else { 0.35 };
    let sx = (u * 3.0 + offset).fract();
    let sy = (v * rows).fract();
    let seam = sx < 0.03 || sy < 0.12;
    let chips = 0.8 + 0.2 * fbm(u, v, 32, 3, 61);
    if seam { 0.5 } else { chips }
}

fn concrete(_m: Material, u: f32, v: f32) -> f32 {
    let base = 0.78 + 0.14 * fbm(u, v, 16, 4, 67);
    let pit = noise(u, v, 64, 71);
    let pit = if pit > 0.93 { -0.18 } else { 0.0 };
    (base + pit + 0.03 * noise(u, v, 128, 73)).clamp(0.0, 1.0)
}

fn limestone(_m: Material, u: f32, v: f32) -> f32 {
    let bands = 0.5 + 0.5 * (v * 32.0 + fbm(u, v, 4, 2, 79) * 3.0).sin();
    0.74 + 0.12 * bands + 0.08 * fbm(u, v, 24, 3, 83)
}

fn granite(_m: Material, u: f32, v: f32) -> f32 {
    let speck = noise(u, v, 96, 89);
    let base = 0.76 + 0.12 * fbm(u, v, 16, 3, 97);
    if speck > 0.82 {
        base + 0.12
    } else if speck < 0.12 {
        base - 0.14
    } else {
        base
    }
}

fn pavement(_m: Material, u: f32, v: f32) -> f32 {
    let sx = (u * 4.0).fract();
    let sy = (v * 4.0).fract();
    let joint = sx < 0.05 || sy < 0.05;
    let shade = 0.7
        + 0.1
            * hash(
                ((v * 4.0).floor() as u32) % 4,
                ((u * 4.0).floor() as u32) % 4,
                101,
            );
    if joint {
        0.45
    } else {
        shade + 0.12 * fbm(u, v, 48, 2, 103)
    }
}

fn pebble(_m: Material, u: f32, v: f32) -> f32 {
    let (nearest, second, id) = cell(u, v, 8);
    let edge = (second - nearest).clamp(0.0, 1.0);
    let stone = 0.55 + 0.35 * id;
    if edge < 0.08 {
        0.35 + edge
    } else {
        stone + 0.08 * (nearest * 8.0).sin()
    }
}

fn cobblestone(_m: Material, u: f32, v: f32) -> f32 {
    let (nearest, second, id) = cell(u, v, 6);
    let edge = (second - nearest).clamp(0.0, 1.0);
    if edge < 0.12 {
        0.34 + edge
    } else {
        0.58 + 0.28 * id + 0.06 * fbm(u, v, 48, 2, 107)
    }
}

fn rock(_m: Material, u: f32, v: f32) -> f32 {
    let base = fbm(u, v, 6, 4, 109);
    let ridges = 0.5 + 0.5 * (base * 24.0).sin();
    0.5 + 0.32 * base + 0.1 * ridges
}

fn sandstone(_m: Material, u: f32, v: f32) -> f32 {
    let bands = 0.5 + 0.5 * (v * 24.0 + fbm(u, v, 4, 2, 113) * 2.0).sin();
    0.7 + 0.16 * bands + 0.08 * fbm(u, v, 64, 2, 127)
}

fn corroded_metal(_m: Material, u: f32, v: f32) -> f32 {
    let patch = fbm(u, v, 6, 4, 131);
    let rust = if patch > 0.55 { -0.25 } else { 0.0 };
    let streak = 0.06 * (u * 40.0 + patch * 8.0).sin();
    0.82 + rust + streak + 0.08 * noise(u, v, 96, 137)
}

fn diamond_plate(_m: Material, u: f32, v: f32) -> f32 {
    let x = u * 8.0;
    let y = v * 8.0;
    let a = (x + y).fract();
    let b = (x - y).fract();
    let diamond = 1.0 - ((a - 0.5).abs() + (b - 0.5).abs()).min(1.0);
    (0.72 + 0.28 * diamond.powi(2)).clamp(0.0, 1.0)
}

fn foil(_m: Material, u: f32, v: f32) -> f32 {
    0.9 + 0.06 * noise(u, v, 128, 139)
}

fn metal(_m: Material, u: f32, v: f32) -> f32 {
    let brush = 0.5 + 0.5 * (v * 160.0 + fbm(u, v, 8, 2, 149) * 5.0).sin();
    0.86 + 0.08 * brush + 0.03 * noise(u, v, 128, 151)
}

fn sand(_m: Material, u: f32, v: f32) -> f32 {
    0.8 + 0.1 * fbm(u, v, 32, 3, 157) + 0.05 * noise(u, v, 128, 163)
}

fn fabric(_m: Material, u: f32, v: f32) -> f32 {
    let weave_x = 0.5 + 0.5 * (u * 128.0).sin();
    let weave_y = 0.5 + 0.5 * (v * 128.0).sin();
    let weave = (weave_x * weave_y).sqrt();
    0.62 + 0.24 * weave + 0.08 * noise(u, v, 32, 167)
}

fn snow(_m: Material, u: f32, v: f32) -> f32 {
    0.9 + 0.06 * fbm(u, v, 8, 3, 173) + 0.03 * noise(u, v, 96, 179)
}

fn ground(_m: Material, u: f32, v: f32) -> f32 {
    let base = 0.62 + 0.18 * fbm(u, v, 8, 4, 181);
    let clod = noise(u, v, 48, 191);
    (base
        + if clod > 0.9 {
            -0.12
        } else {
            0.05 * (clod - 0.5)
        })
    .clamp(0.0, 1.0)
}

fn asphalt(_m: Material, u: f32, v: f32) -> f32 {
    let grit = noise(u, v, 96, 193);
    let base = 0.4 + 0.1 * fbm(u, v, 16, 3, 197);
    if grit > 0.9 { base + 0.18 } else { base }
}

fn salt(_m: Material, u: f32, v: f32) -> f32 {
    let crystal = noise(u, v, 64, 199);
    let base = 0.82 + 0.08 * fbm(u, v, 16, 2, 211);
    if crystal > 0.8 { base + 0.1 } else { base }
}

fn ice(_m: Material, u: f32, v: f32) -> f32 {
    let (nearest, second, _) = cell(u, v, 6);
    let crack = (second - nearest).clamp(0.0, 1.0);
    let surface = 0.82 + 0.08 * fbm(u, v, 8, 3, 223);
    if crack < 0.04 { 0.6 } else { surface }
}

fn water(_m: Material, u: f32, v: f32) -> f32 {
    0.5 + 0.22 * (std::f32::consts::TAU * (u * 2.0 + v)).sin()
        + 0.18 * (std::f32::consts::TAU * (u - v * 3.0)).sin()
        + 0.1 * (std::f32::consts::TAU * (u * 5.0 + v * 2.0)).sin()
}

fn marble(_m: Material, u: f32, v: f32) -> f32 {
    let warp = fbm(u, v, 4, 4, 227) * 4.0;
    let vein = 0.5 + 0.5 * (u * 14.0 + v * 4.0 + warp).sin();
    let vein = vein.powi(8);
    0.86 - 0.3 * vein + 0.05 * fbm(u, v, 32, 2, 229)
}

fn basalt(_m: Material, u: f32, v: f32) -> f32 {
    let columns = 0.5 + 0.5 * (u * 20.0 + fbm(u, v, 4, 2, 233) * 4.0).sin();
    let base = 0.42 + 0.12 * fbm(u, v, 16, 3, 239);
    base + 0.08 * columns
}

fn cracked_lava(_m: Material, u: f32, v: f32) -> f32 {
    let (nearest, second, _) = cell(u, v, 5);
    let crack = (second - nearest).clamp(0.0, 1.0);
    let base = 0.25 + 0.1 * fbm(u, v, 16, 3, 241);
    if crack < 0.06 { 0.95 } else { base }
}

fn cardboard(_m: Material, u: f32, v: f32) -> f32 {
    let flutes = 0.5 + 0.5 * (u * 64.0).sin();
    0.68 + 0.12 * flutes + 0.06 * noise(u, v, 32, 251)
}

fn ceramic_tiles(_m: Material, u: f32, v: f32) -> f32 {
    let sx = (u * 4.0).fract();
    let sy = (v * 4.0).fract();
    if sx < 0.04 || sy < 0.04 {
        0.55
    } else {
        0.9 + 0.04 * fbm(u, v, 32, 2, 257)
    }
}

fn clay_roof_tiles(_m: Material, u: f32, v: f32) -> f32 {
    let rows = 6.0;
    let row = (v * rows).floor();
    let offset = if row as i32 % 2 == 0 { 0.0 } else { 0.5 };
    let sx = (u * 4.0 + offset).fract();
    let sy = (v * rows).fract();
    let barrel = (sx * std::f32::consts::PI).sin();
    if sy < 0.08 {
        0.5
    } else {
        0.62 + 0.3 * barrel + 0.05 * noise(u, v, 16, 263)
    }
}

fn roof_shingles(_m: Material, u: f32, v: f32) -> f32 {
    let rows = 8.0;
    let row = (v * rows).floor();
    let offset = if row as i32 % 2 == 0 { 0.0 } else { 0.5 };
    let sx = (u * 4.0 + offset).fract();
    let sy = (v * rows).fract();
    let scallop = 1.0 - ((sx - 0.5).abs() * 2.0).powi(2);
    if sy < 0.1 {
        0.45
    } else {
        0.6 + 0.25 * scallop + 0.06 * noise(u, v, 48, 269)
    }
}

fn leather(_m: Material, u: f32, v: f32) -> f32 {
    let (nearest, second, id) = cell(u, v, 24);
    let bump = (second - nearest).clamp(0.0, 1.0);
    let base = 0.62 + 0.12 * id;
    (base + 0.1 * bump + 0.04 * noise(u, v, 64, 271)).clamp(0.0, 1.0)
}

fn plaster(_m: Material, u: f32, v: f32) -> f32 {
    0.86 + 0.06 * fbm(u, v, 16, 3, 277) + 0.02 * noise(u, v, 96, 281)
}

fn rubber(_m: Material, u: f32, v: f32) -> f32 {
    0.32 + 0.08 * fbm(u, v, 16, 3, 283) + 0.02 * noise(u, v, 128, 293)
}

#[cfg(test)]
mod tests {
    use super::{
        MATERIAL_ATLAS_COLUMNS, MATERIAL_ATLAS_ROWS, MATERIAL_TILE_SIZE, MaterialTextures,
        tile_origin,
    };
    use crate::material::Material;
    use crate::scene::TextureData;

    #[test]
    fn the_atlas_has_a_tile_for_every_material() {
        let textures = MaterialTextures::procedural();
        for material in Material::ALL {
            let layer = material.atlas_index();
            assert!(layer < MATERIAL_ATLAS_COLUMNS * MATERIAL_ATLAS_ROWS);
            let (x, y) = tile_origin(layer);
            assert!(x + MATERIAL_TILE_SIZE <= textures.diffuse().width);
            assert!(y + MATERIAL_TILE_SIZE <= textures.diffuse().height);
        }
        assert_eq!(textures.diffuse().width, textures.normal().width);
        assert_eq!(textures.diffuse().height, textures.specular().height);
    }

    #[test]
    fn procedural_generation_is_deterministic() {
        let first = MaterialTextures::procedural();
        let second = MaterialTextures::procedural();
        assert_eq!(first.diffuse().rgba, second.diffuse().rgba);
        assert_eq!(first.normal().rgba, second.normal().rgba);
        assert_eq!(first.specular().rgba, second.specular().rgba);
    }

    #[test]
    fn brick_and_grass_tiles_are_not_flat() {
        let textures = MaterialTextures::procedural();
        for material in [Material::Brick, Material::Grass, Material::Concrete] {
            let index = material.atlas_index();
            let (origin_x, origin_y) = tile_origin(index);
            let stride = textures.diffuse().width as usize;
            let first = textures.diffuse().rgba
                [((origin_y * textures.diffuse().width + origin_x) * 4) as usize];
            let mut varying = false;
            for y in 0..MATERIAL_TILE_SIZE {
                for x in 0..MATERIAL_TILE_SIZE {
                    let offset = (((origin_y + y) as usize) * stride + (origin_x + x) as usize) * 4;
                    if textures.diffuse().rgba[offset].abs_diff(first) > 4 {
                        varying = true;
                        break;
                    }
                }
            }
            assert!(varying, "{material:?} tile is flat");
        }
    }

    #[test]
    fn normal_tiles_point_outward() {
        let textures = MaterialTextures::procedural();
        let index = Material::Brick.atlas_index();
        let (origin_x, origin_y) = tile_origin(index);
        let stride = textures.normal().width as usize;
        for y in 0..MATERIAL_TILE_SIZE {
            for x in 0..MATERIAL_TILE_SIZE {
                let offset = (((origin_y + y) as usize) * stride + (origin_x + x) as usize) * 4;
                assert!(textures.normal().rgba[offset + 2] >= 128);
            }
        }
    }

    #[test]
    fn an_override_replaces_one_tile() {
        let mut textures = MaterialTextures::procedural();
        let before = textures.diffuse().rgba.clone();
        let replacement = TextureData::new(2, 2, [7, 7, 7, 255].repeat(4)).expect("image");
        textures.set_tile(Material::Brick, Some(&replacement), None, None, None, None);
        let index = Material::Brick.atlas_index();
        let (origin_x, origin_y) = tile_origin(index);
        let offset = ((origin_y * textures.diffuse().width + origin_x) * 4) as usize;
        assert_eq!(textures.diffuse().rgba[offset], 7);
        assert_ne!(before, textures.diffuse().rgba);
    }
}
