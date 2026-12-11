//! RGBA8 textures, bilinear sampling and the five procedural defaults.
//!
//! The engine ships no particle art. [`DefaultTextures`] generates the
//! sparkle, flame, smoke, detail-cloud and warp-noise images in code; they are
//! the complete rustblox-original default set described by the spec.

use std::collections::HashMap;
use std::f32::consts::FRAC_1_SQRT_2;

use rbx_math::Vector2;

use crate::error::EffectError;

/// The content string that the tracker uses for the default particle sparkle.
pub const DEFAULT_PARTICLE_TEXTURE: &str = "rbxasset://textures/particles/sparkles_main.dds";

/// The side of every procedural default texture, in pixels.
pub const PROCEDURAL_TEXTURE_SIZE: u32 = 64;

/// A decoded RGBA8 image with bilinear sampling.
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Texture {
    /// Builds a texture from tightly packed RGBA8 pixels.
    ///
    /// The buffer must hold exactly `width * height * 4` bytes and neither
    /// dimension may be zero.
    pub fn from_rgba8(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, EffectError> {
        if width == 0 || height == 0 {
            return Err(EffectError::InvalidTextureSize { width, height });
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(EffectError::PixelBufferLength {
                expected: usize::MAX,
                actual: rgba.len(),
            })?;
        if rgba.len() != expected {
            return Err(EffectError::PixelBufferLength {
                expected,
                actual: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// The image width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The image height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The tightly packed RGBA8 bytes.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The RGBA value of a texel, or `None` outside the image.
    pub fn texel(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let pixel = self.rgba.get(index..index + 4)?;
        Some([
            f32::from(pixel[0]) / 255.0,
            f32::from(pixel[1]) / 255.0,
            f32::from(pixel[2]) / 255.0,
            f32::from(pixel[3]) / 255.0,
        ])
    }

    /// Bilinearly samples the whole image.
    ///
    /// `u` runs left to right and `v` top to bottom. Clamp addressing pins
    /// out-of-range coordinates to the edge texel; repeat addressing wraps
    /// them.
    pub fn sample(&self, u: f32, v: f32, addressing: Addressing) -> [f32; 4] {
        self.sample_texel_coordinates(
            u * self.width as f32 - 0.5,
            v * self.height as f32 - 0.5,
            addressing,
            (0.0, 0.0),
            (self.width as f32, self.height as f32),
        )
    }

    /// Bilinearly samples one sub-rectangle of the image.
    ///
    /// `u` and `v` are local to the rectangle. Sampling never bleeds outside
    /// the rectangle, which makes a flipbook frame exact even at its edges.
    pub fn sample_region(&self, rect: UvRect, u: f32, v: f32) -> [f32; 4] {
        let x = (rect.u0 + (rect.u1 - rect.u0) * u) * self.width as f32 - 0.5;
        let y = (rect.v0 + (rect.v1 - rect.v0) * v) * self.height as f32 - 0.5;
        self.sample_texel_coordinates(
            x,
            y,
            Addressing::Clamp,
            (rect.u0 * self.width as f32, rect.v0 * self.height as f32),
            (rect.u1 * self.width as f32, rect.v1 * self.height as f32),
        )
    }

    fn sample_texel_coordinates(
        &self,
        x: f32,
        y: f32,
        addressing: Addressing,
        lo: (f32, f32),
        hi: (f32, f32),
    ) -> [f32; 4] {
        let x0 = x.floor();
        let y0 = y.floor();
        let tx = x - x0;
        let ty = y - y0;
        let four = [
            self.fetch(x0 as i32, y0 as i32, addressing, lo, hi),
            self.fetch(x0 as i32 + 1, y0 as i32, addressing, lo, hi),
            self.fetch(x0 as i32, y0 as i32 + 1, addressing, lo, hi),
            self.fetch(x0 as i32 + 1, y0 as i32 + 1, addressing, lo, hi),
        ];
        let mut result = [0.0; 4];
        for channel in 0..4 {
            let top = four[0][channel] + (four[1][channel] - four[0][channel]) * tx;
            let bottom = four[2][channel] + (four[3][channel] - four[2][channel]) * tx;
            result[channel] = top + (bottom - top) * ty;
        }
        result
    }

    fn fetch(
        &self,
        x: i32,
        y: i32,
        addressing: Addressing,
        lo: (f32, f32),
        hi: (f32, f32),
    ) -> [f32; 4] {
        let wrap = |value: i32, limit: u32| -> u32 {
            if limit == 0 {
                0
            } else {
                value.rem_euclid(limit as i32) as u32
            }
        };
        let (x, y) = match addressing {
            Addressing::Clamp => {
                let min_x = lo.0.floor() as i32;
                let max_x = (hi.0.ceil() as i32 - 1).max(min_x);
                let min_y = lo.1.floor() as i32;
                let max_y = (hi.1.ceil() as i32 - 1).max(min_y);
                (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
            }
            Addressing::Repeat => (wrap(x, self.width) as i32, wrap(y, self.height) as i32),
        };
        if x < 0 || y < 0 {
            return [0.0; 4];
        }
        self.texel(x as u32, y as u32).unwrap_or([0.0; 4])
    }
}

/// Texture coordinate wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Addressing {
    /// Pin coordinates to the edge.
    Clamp,
    /// Wrap coordinates around.
    Repeat,
}

/// An axis-aligned UV rectangle; `v0` is the top edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UvRect {
    /// Left coordinate.
    pub u0: f32,
    /// Top coordinate.
    pub v0: f32,
    /// Right coordinate.
    pub u1: f32,
    /// Bottom coordinate.
    pub v1: f32,
}

impl UvRect {
    /// The whole image.
    pub const FULL: Self = Self {
        u0: 0.0,
        v0: 0.0,
        u1: 1.0,
        v1: 1.0,
    };

    /// Builds a rectangle from its edges.
    pub const fn new(u0: f32, v0: f32, u1: f32, v1: f32) -> Self {
        Self { u0, v0, u1, v1 }
    }

    /// The rectangle of a row-major flipbook frame.
    pub fn frame(column: u32, row: u32, columns: u32, rows: u32) -> Self {
        let columns = columns.max(1) as f32;
        let rows = rows.max(1) as f32;
        let left = column as f32 / columns;
        let top = row as f32 / rows;
        Self {
            u0: left,
            v0: top,
            u1: (column as f32 + 1.0) / columns,
            v1: (row as f32 + 1.0) / rows,
        }
    }

    /// The width in UV units.
    pub fn width(self) -> f32 {
        self.u1 - self.u0
    }

    /// The height in UV units.
    pub fn height(self) -> f32 {
        self.v1 - self.v0
    }
}

/// A texture registered in a [`TextureSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureId(u32);

impl TextureId {
    /// The registry index.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// One of the five procedural defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinTexture {
    /// The sparkle used by the default emitter and `Sparkles`.
    Sparkle,
    /// The teardrop flame used by `Fire` and the explosion fireball.
    Flame,
    /// The round puff used by `Smoke` and the explosion puff.
    Smoke,
    /// The detail-layer cloud.
    DetailCloud,
    /// The warp-field noise.
    WarpNoise,
}

/// The five generated procedural images.
#[derive(Debug, Clone, PartialEq)]
pub struct DefaultTextures {
    /// Sparkle.
    pub sparkle: Texture,
    /// Flame.
    pub flame: Texture,
    /// Smoke.
    pub smoke: Texture,
    /// Detail cloud.
    pub detail_cloud: Texture,
    /// Warp noise.
    pub warp_noise: Texture,
}

impl DefaultTextures {
    /// Generates every default image.
    pub fn generate() -> Self {
        Self {
            sparkle: generate_sparkle(),
            flame: generate_flame(),
            smoke: generate_smoke(),
            detail_cloud: generate_detail_cloud(),
            warp_noise: generate_warp_noise(),
        }
    }
}

impl Default for DefaultTextures {
    fn default() -> Self {
        Self::generate()
    }
}

/// A set of textures keyed by content string, with the procedural defaults
/// always present.
#[derive(Debug, Clone)]
pub struct TextureSet {
    textures: Vec<Texture>,
    by_content: HashMap<String, TextureId>,
    sparkle: TextureId,
    flame: TextureId,
    smoke: TextureId,
    detail_cloud: TextureId,
    warp_noise: TextureId,
}

impl TextureSet {
    /// Builds a set containing the five procedural defaults.
    pub fn new() -> Self {
        let defaults = DefaultTextures::generate();
        let textures = vec![
            defaults.sparkle,
            defaults.flame,
            defaults.smoke,
            defaults.detail_cloud,
            defaults.warp_noise,
        ];
        Self {
            textures,
            by_content: HashMap::new(),
            sparkle: TextureId(0),
            flame: TextureId(1),
            smoke: TextureId(2),
            detail_cloud: TextureId(3),
            warp_noise: TextureId(4),
        }
    }

    /// Builds a set from already generated defaults.
    pub fn with_defaults(defaults: DefaultTextures) -> Self {
        let textures = vec![
            defaults.sparkle,
            defaults.flame,
            defaults.smoke,
            defaults.detail_cloud,
            defaults.warp_noise,
        ];
        Self {
            textures,
            by_content: HashMap::new(),
            sparkle: TextureId(0),
            flame: TextureId(1),
            smoke: TextureId(2),
            detail_cloud: TextureId(3),
            warp_noise: TextureId(4),
        }
    }

    /// Registers a custom texture under a content string and returns its id.
    ///
    /// Registering the same content again replaces the lookup; the previous
    /// image stays addressable by its old id.
    pub fn insert(&mut self, content: impl Into<String>, texture: Texture) -> TextureId {
        let id = TextureId(self.textures.len() as u32);
        self.textures.push(texture);
        self.by_content.insert(content.into(), id);
        id
    }

    /// Resolves a content string.
    ///
    /// The tracker's default sparkle URI always maps to the procedural
    /// sparkle without a content-store lookup. An empty or unknown string
    /// returns `None`; the caller draws a solid colour instead.
    pub fn lookup(&self, content: &str) -> Option<TextureId> {
        if content == DEFAULT_PARTICLE_TEXTURE {
            return Some(self.sparkle);
        }
        self.by_content.get(content).copied()
    }

    /// The image behind an id.
    pub fn get(&self, id: TextureId) -> Option<&Texture> {
        self.textures.get(id.0 as usize)
    }

    /// The id of a procedural default.
    pub const fn builtin(&self, builtin: BuiltinTexture) -> TextureId {
        match builtin {
            BuiltinTexture::Sparkle => self.sparkle,
            BuiltinTexture::Flame => self.flame,
            BuiltinTexture::Smoke => self.smoke,
            BuiltinTexture::DetailCloud => self.detail_cloud,
            BuiltinTexture::WarpNoise => self.warp_noise,
        }
    }

    /// The number of registered images, including the defaults.
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    /// Whether the set holds no images. A freshly built set always has five.
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }
}

impl Default for TextureSet {
    fn default() -> Self {
        Self::new()
    }
}

fn generate<F>(mut shade: F) -> Texture
where
    F: FnMut(u32, u32, f32, f32) -> [f32; 4],
{
    let size = PROCEDURAL_TEXTURE_SIZE;
    let mut rgba = vec![0_u8; (size * size * 4) as usize];
    for (index, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = index as u32 % size;
        let y = index as u32 / size;
        let u = (x as f32 + 0.5) / size as f32;
        let v = (y as f32 + 0.5) / size as f32;
        let sample = shade(x, y, u, v);
        for channel in 0..4 {
            pixel[channel] = (sample[channel].clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Texture {
        width: size,
        height: size,
        rgba,
    }
}

fn hash32(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^= value >> 16;
    value
}

fn lattice(x: i32, y: i32, seed: u32) -> f32 {
    let hashed =
        hash32((x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed);
    (hashed as f32) / (u32::MAX as f32)
}

fn smoothstep(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

fn value_noise(u: f32, v: f32, seed: u32) -> f32 {
    let x0 = u.floor();
    let y0 = v.floor();
    let tx = smoothstep(u - x0);
    let ty = smoothstep(v - y0);
    let x0 = x0 as i32;
    let y0 = y0 as i32;
    let top = lattice(x0, y0, seed) * (1.0 - tx) + lattice(x0 + 1, y0, seed) * tx;
    let bottom = lattice(x0, y0 + 1, seed) * (1.0 - tx) + lattice(x0 + 1, y0 + 1, seed) * tx;
    top * (1.0 - ty) + bottom * ty
}

fn fbm(u: f32, v: f32, seed: u32) -> f32 {
    (value_noise(4.0 * u, 4.0 * v, seed)
        + 0.5 * value_noise(8.0 * u, 8.0 * v, seed + 1)
        + 0.25 * value_noise(16.0 * u, 16.0 * v, seed + 2)
        + 0.125 * value_noise(32.0 * u, 32.0 * v, seed + 3))
        / 1.875
}

fn sparkle_rays(dx: f32, dy: f32) -> f32 {
    let horizontal =
        (1.0 - dy.abs() / 0.045).clamp(0.0, 1.0) * (1.0 - dx.abs() / 0.48).clamp(0.0, 1.0);
    let vertical =
        (1.0 - dx.abs() / 0.045).clamp(0.0, 1.0) * (1.0 - dy.abs() / 0.48).clamp(0.0, 1.0);
    horizontal.max(vertical)
}

fn generate_sparkle() -> Texture {
    generate(|x, y, _, _| {
        let dx = (x as f32 + 0.5) / 64.0 - 0.5;
        let dy = (y as f32 + 0.5) / 64.0 - 0.5;
        let distance = (dx * dx + dy * dy).sqrt() / 0.5;
        let core = (1.0 - distance / 0.35).clamp(0.0, 1.0).powi(2);
        let rays = sparkle_rays(dx, dy);
        let cos = FRAC_1_SQRT_2;
        let rotated_x = dx * cos - dy * cos;
        let rotated_y = dx * cos + dy * cos;
        let diagonal = 0.5 * sparkle_rays(rotated_x, rotated_y);
        let alpha = (0.8 * core + 0.9 * rays + 0.3 * diagonal).clamp(0.0, 1.0);
        [1.0, 1.0, 1.0, alpha]
    })
}

fn generate_flame() -> Texture {
    generate(|x, y, u, v| {
        let dx = (x as f32 + 0.5) / 64.0 - 0.5;
        let dy = (y as f32 + 0.5) / 64.0 - 0.5;
        let teardrop = (1.0 - (dx / 0.45).powi(2) - (dy / 0.60).powi(2))
            .clamp(0.0, 1.0)
            .powf(1.5);
        let mottling = 0.55 + 0.45 * fbm(u, v, 7);
        let taper = (0.55 + 0.45 * (0.5 - dy)).clamp(0.0, 1.0);
        [1.0, 1.0, 1.0, (teardrop * mottling * taper).clamp(0.0, 1.0)]
    })
}

fn generate_smoke() -> Texture {
    generate(|x, y, u, v| {
        let dx = (x as f32 + 0.5) / 64.0 - 0.5;
        let dy = (y as f32 + 0.5) / 64.0 - 0.5;
        let radius = (dx * dx + dy * dy).sqrt() / 0.5;
        let puff = (1.0 - radius).clamp(0.0, 1.0).powi(2);
        let mottling = fbm(u, v, 11);
        let grey = 0.85 + 0.15 * mottling;
        let alpha = (puff * (0.45 + 0.55 * mottling) * 0.8).clamp(0.0, 1.0);
        [grey, grey, grey, alpha]
    })
}

fn generate_detail_cloud() -> Texture {
    generate(|_, _, u, v| {
        let grey = 0.55 + 0.45 * fbm(u, v, 17);
        [grey, grey, grey, 1.0]
    })
}

fn generate_warp_noise() -> Texture {
    generate(|_, _, u, v| {
        let red = 0.5 + 0.45 * value_noise(4.0 * u, 4.0 * v, 1);
        let green = 0.5 + 0.45 * value_noise(4.0 * u, 4.0 * v, 2);
        [red, green, 0.0, 1.0]
    })
}

/// Samples a layered particle texture at `uv`.
///
/// The base uses clamp addressing; the detail and warp layers use repeat
/// addressing. `uv` is the base quad coordinate in `0..=1`; a flipbook caller
/// must map into its frame before calling. The detail and warp layers are only
/// used when their textures are supplied; the caller decides whether the
/// corresponding toggle is on.
pub fn sample_layered_texture(
    base: &Texture,
    detail: Option<&Texture>,
    warp: Option<&Texture>,
    layers: &crate::particle::ParticleLayers,
    uv: Vector2,
) -> [f32; 4] {
    let mut base_uv = uv;
    let mut detail_delta = Vector2::new(0.0, 0.0);
    if let Some(warp_texture) = warp {
        let warp_uv = layer_uv(
            uv,
            layers.warp_size,
            layers.warp_squash,
            layers.warp_rotation,
            layers.warp_scroll,
        );
        let field = warp_texture.sample(warp_uv.x, warp_uv.y, Addressing::Repeat);
        let delta_base = Vector2::new(
            (field[0] - 0.5) * 0.2 * layers.base_warp_strength,
            (field[1] - 0.5) * 0.2 * layers.base_warp_strength,
        );
        detail_delta = Vector2::new(
            (field[0] - 0.5) * 0.2 * layers.detail_warp_strength,
            (field[1] - 0.5) * 0.2 * layers.detail_warp_strength,
        );
        base_uv = base_uv + delta_base;
    }
    let mut result = base.sample(base_uv.x, base_uv.y, Addressing::Clamp);
    result[3] = erode_alpha(result[3], layers.alpha_erosion);
    if let Some(detail_texture) = detail {
        let detail_uv = layer_uv(
            uv,
            layers.detail_size,
            layers.detail_squash,
            layers.detail_rotation,
            layers.detail_scroll,
        ) + detail_delta;
        let detail_sample = detail_texture.sample(detail_uv.x, detail_uv.y, Addressing::Repeat);
        for channel in 0..3 {
            let multiplier = 1.0 + (detail_sample[channel] - 1.0) * detail_sample[3];
            result[channel] *= multiplier;
        }
        result[3] *= detail_sample[3];
    }
    result
}

fn layer_uv(uv: Vector2, size: f32, squash: f32, rotation: f32, scroll: Vector2) -> Vector2 {
    let size = size.max(0.001);
    let (width_scale, height_scale) = crate::particle::squash_scales(squash);
    let scale = Vector2::new(size * width_scale, size * height_scale);
    let angle = rotation.to_radians();
    let (sin, cos) = angle.sin_cos();
    let centred = uv - Vector2::new(0.5, 0.5);
    let rotated = Vector2::new(
        centred.x * cos - centred.y * sin,
        centred.x * sin + centred.y * cos,
    );
    let scaled = Vector2::new(rotated.x / scale.x, rotated.y / scale.y);
    scaled + Vector2::new(0.5, 0.5) + scroll
}

fn erode_alpha(alpha: f32, erosion: f32) -> f32 {
    let erosion = erosion.clamp(0.0, 1.0);
    if erosion >= 1.0 {
        0.0
    } else {
        ((alpha - erosion) / (1.0 - erosion)).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Addressing, BuiltinTexture, DefaultTextures, Texture, TextureSet, UvRect, generate_smoke,
        generate_sparkle, generate_warp_noise,
    };

    #[test]
    fn rejects_bad_dimensions_and_buffers() {
        assert!(Texture::from_rgba8(0, 1, vec![]).is_err());
        assert!(Texture::from_rgba8(1, 1, vec![0; 3]).is_err());
        assert!(Texture::from_rgba8(1, 1, vec![0; 4]).is_ok());
    }

    #[test]
    fn default_images_are_the_specified_size() {
        let defaults = DefaultTextures::generate();
        for texture in [
            &defaults.sparkle,
            &defaults.flame,
            &defaults.smoke,
            &defaults.detail_cloud,
            &defaults.warp_noise,
        ] {
            assert_eq!(texture.width(), 64);
            assert_eq!(texture.height(), 64);
            assert_eq!(texture.rgba().len(), 64 * 64 * 4);
        }
        let set = TextureSet::new();
        assert_eq!(set.len(), 5);
        assert!(set.lookup(super::DEFAULT_PARTICLE_TEXTURE).is_some());
        assert_eq!(
            set.lookup(super::DEFAULT_PARTICLE_TEXTURE),
            Some(set.builtin(BuiltinTexture::Sparkle))
        );
        assert!(set.lookup("").is_none());
    }

    #[test]
    fn sparkle_is_bright_at_the_centre_and_dark_at_the_edge() {
        let sparkle = generate_sparkle();
        let centre = sparkle.texel(32, 32).unwrap()[3];
        let corner = sparkle.texel(0, 0).unwrap()[3];
        assert!(centre > 0.9);
        assert!(corner < 0.1);
    }

    #[test]
    fn smoke_has_a_soft_peak_below_one() {
        let smoke = generate_smoke();
        let centre = smoke.texel(32, 32).unwrap();
        assert!((0.3..=0.8).contains(&centre[3]));
        assert_eq!(centre[0], centre[1]);
        assert_eq!(centre[1], centre[2]);
    }

    #[test]
    fn warp_noise_has_no_blue_and_neutralish_channels() {
        let warp = generate_warp_noise();
        for x in [0, 15, 32, 63] {
            let pixel = warp.texel(x, 32).unwrap();
            assert_eq!(pixel[2], 0.0);
            assert!((0.05..=0.95).contains(&pixel[0]));
            assert!((0.05..=0.95).contains(&pixel[1]));
            assert_eq!(pixel[3], 1.0);
        }
    }

    #[test]
    fn clamp_and_repeat_wrap_differently() {
        let texture = Texture::from_rgba8(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        let left_clamped = texture.sample(-0.1, 0.5, Addressing::Clamp);
        assert!(left_clamped[0] > 0.9);
        let repeated = texture.sample(-0.25, 0.5, Addressing::Repeat);
        assert!(repeated[1] > 0.9);
    }

    #[test]
    fn region_sampling_stays_inside_the_rectangle() {
        let texture = Texture::from_rgba8(
            2,
            2,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 255],
        )
        .unwrap();
        let left = texture.sample_region(UvRect::new(0.0, 0.0, 0.5, 1.0), 1.0, 0.0);
        assert!(left[0] > 0.9);
    }
}
