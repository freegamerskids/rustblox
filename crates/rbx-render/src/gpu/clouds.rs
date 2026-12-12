//! The deterministic 3D noise volume the volumetric cloud pass samples.
//!
//! The reference uploads baked cloud distance-field, detail and advection
//! textures. rustblox has no such content, so the renderer builds its own
//! periodic volume: the red channel is the low-frequency billow field that
//! coverage thresholds, green and blue are finer detail octaves that erode
//! the edge, and alpha is a broad weather field that varies coverage over
//! the sky so the wrapped volume does not read as one repeated tile. The
//! volume is generated once per process and uploaded as an `Rgba8Unorm`
//! `texture_3d`.
//!
//! The noise is a periodic value-noise fBm. Every octave's lattice period
//! divides the volume resolution, so the texture wraps seamlessly under the
//! sampler's repeat address mode, and a fixed hash makes captures
//! deterministic.

use std::sync::LazyLock;

/// Edge length of the volume, in texels (a power of two so octaves wrap).
pub(crate) const NOISE_SIZE: usize = 64;

/// The generated RGBA volume, `NOISE_SIZE^3 * 4` bytes.
pub(crate) fn noise_bytes() -> &'static [u8] {
    static DATA: LazyLock<Vec<u8>> = LazyLock::new(build);
    &DATA
}

fn smoothstep(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

fn hash(x: u32, y: u32, z: u32, seed: u32) -> f32 {
    let mut value = x
        .wrapping_mul(0x8da6_b343)
        .wrapping_add(y.wrapping_mul(0xd816_3841))
        .wrapping_add(z.wrapping_mul(0xcb1a_b31f))
        .wrapping_add(seed.wrapping_mul(0x1656_67b1));
    value ^= value >> 15;
    value = value.wrapping_mul(0x2c1b_3c6d);
    value ^= value >> 12;
    value = value.wrapping_mul(0x297a_2d39);
    value ^= value >> 15;
    (value >> 8) as f32 / 16_777_215.0
}

/// Trilinear value noise with per-axis lattice periods that divide
/// [`NOISE_SIZE`], so every octave wraps at the volume edge.
fn value_noise(
    x: f32,
    y: f32,
    z: f32,
    x_period: u32,
    y_period: u32,
    z_period: u32,
    seed: u32,
) -> f32 {
    let x_period = x_period.max(1);
    let y_period = y_period.max(1);
    let z_period = z_period.max(1);
    let fx = x * x_period as f32;
    let fy = y * y_period as f32;
    let fz = z * z_period as f32;
    let ix = fx.floor();
    let iy = fy.floor();
    let iz = fz.floor();
    let tx = smoothstep(fx - ix);
    let ty = smoothstep(fy - iy);
    let tz = smoothstep(fz - iz);
    let x0 = (ix as i64).rem_euclid(x_period as i64) as u32;
    let y0 = (iy as i64).rem_euclid(y_period as i64) as u32;
    let z0 = (iz as i64).rem_euclid(z_period as i64) as u32;
    let x1 = (x0 + 1) % x_period;
    let y1 = (y0 + 1) % y_period;
    let z1 = (z0 + 1) % z_period;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c000 = hash(x0, y0, z0, seed);
    let c100 = hash(x1, y0, z0, seed);
    let c010 = hash(x0, y1, z0, seed);
    let c110 = hash(x1, y1, z0, seed);
    let c001 = hash(x0, y0, z1, seed);
    let c101 = hash(x1, y0, z1, seed);
    let c011 = hash(x0, y1, z1, seed);
    let c111 = hash(x1, y1, z1, seed);
    let bottom = lerp(lerp(c000, c100, tx), lerp(c010, c110, tx), ty);
    let top = lerp(lerp(c001, c101, tx), lerp(c011, c111, tx), ty);
    lerp(bottom, top, tz)
}

/// One fBm octave: `(x period, y period, z period, amplitude)`.
type Octave = (u32, u32, u32, f32);

fn fbm(x: f32, y: f32, z: f32, octaves: &[Octave], seed: u32) -> f32 {
    let mut value = 0.0;
    let mut weight = 0.0;
    for (x_period, y_period, z_period, amplitude) in octaves {
        value += value_noise(x, y, z, *x_period, *y_period, *z_period, seed) * amplitude;
        weight += amplitude;
    }
    value / weight
}

fn build() -> Vec<u8> {
    let mut data = Vec::with_capacity(NOISE_SIZE * NOISE_SIZE * NOISE_SIZE * 4);
    // The vertical periods stay small: a view ray sees one vertical column
    // through the thin slab, so cloud cells must stay coherent over height
    // or the integration fills every gap and the sky turns overcast.
    let warp_x = [(2, 2, 1, 1.0), (4, 4, 2, 0.5)];
    let warp_y = [(3, 3, 1, 1.0), (6, 6, 2, 0.5)];
    let warp_z = [(2, 2, 1, 1.0), (4, 4, 1, 0.5)];
    let warp2_x = [(4, 4, 2, 0.6), (8, 8, 4, 0.4)];
    let warp2_y = [(6, 6, 2, 0.6), (12, 12, 4, 0.4)];
    let warp2_z = [(4, 4, 2, 0.6), (8, 8, 2, 0.4)];
    let billow = [(4, 4, 2, 0.55), (8, 8, 3, 0.30), (16, 16, 4, 0.15)];
    let detail = [(12, 12, 4, 0.50), (24, 24, 6, 0.30), (48, 48, 8, 0.20)];
    let wispy = [(20, 20, 8, 0.6), (40, 40, 12, 0.4)];
    // One broad field over the whole periodic volume: two cells across the
    // repeat, so coverage drifts from broken to overcast across the sky.
    let weather = [(2, 2, 2, 0.65), (4, 4, 4, 0.35)];
    for z in 0..NOISE_SIZE {
        for y in 0..NOISE_SIZE {
            for x in 0..NOISE_SIZE {
                let u = x as f32 / NOISE_SIZE as f32;
                let v = y as f32 / NOISE_SIZE as f32;
                let w = z as f32 / NOISE_SIZE as f32;
                // Domain warp: a low-frequency field displaces the billow
                // sample, turning the fBm into separated cauliflower cells
                // instead of a smooth grey wash.
                let warp = 0.30;
                let wx = fbm(u, v, w, &warp_x, 0x51ed_2701) - 0.5;
                let wy = fbm(u, v, w, &warp_y, 0x7f4a_7c15) - 0.5;
                let wz = fbm(u, v, w, &warp_z, 0x2545_f491) - 0.5;
                // A second, higher-frequency warp rides on the first. The
                // single warp leaves the billow lattice regular enough to
                // see one cell shape repeat across the sky; the extra
                // displacement over medium scales breaks that alignment
                // without changing the field's distribution.
                let wx2 = fbm(u + 0.37, v - 0.21, w + 0.11, &warp2_x, 0x68e3_1f0d) - 0.5;
                let wy2 = fbm(u - 0.19, v + 0.41, w - 0.07, &warp2_y, 0x1b87_3c55) - 0.5;
                let wz2 = fbm(u + 0.53, v + 0.13, w + 0.29, &warp2_z, 0x70a4_9e11) - 0.5;
                let raw = fbm(
                    u + wx * warp + wx2 * 0.25,
                    v + wy * warp + wy2 * 0.25,
                    w + wz * warp * 0.5 + wz2 * 0.20,
                    &billow,
                    0x9e37_79b9,
                );
                // Stretch the warped fBm about its midpoint. The fBm's
                // variance is small, so the field is expanded directly; a
                // billow ridge transform would saturate near 1 instead.
                let base = 0.5 + (raw - 0.5) * 2.6;
                let eroded = fbm(u, v, w, &detail, 0x85eb_ca6b);
                let wisp = fbm(u, v, w, &wispy, 0xc2b2_ae35);
                let weather = fbm(u, v, w, &weather, 0x4f1b_bcd3);
                // Stretch the detail fields about their midpoints so the
                // erosion has a useful range.
                let red = base.clamp(0.0, 1.0);
                let green = (0.5 + (eroded - 0.5) * 2.2).clamp(0.0, 1.0);
                let blue = (0.5 + (wisp - 0.5) * 2.4).clamp(0.0, 1.0);
                // The two-cell octave dominates the weather fBm and its
                // lattice mean is 0.57; recentre there so the shader's
                // zero-mean modulation does not shift coverage.
                let alpha = (0.5 + (weather - 0.57) * 1.8).clamp(0.0, 1.0);
                data.push((red * 255.0).round() as u8);
                data.push((green * 255.0).round() as u8);
                data.push((blue * 255.0).round() as u8);
                data.push((alpha * 255.0).round() as u8);
            }
        }
    }
    data
}

/// The uploaded cloud noise volume and its view.
#[derive(Debug)]
pub(crate) struct CloudNoise {
    view: wgpu::TextureView,
}

impl CloudNoise {
    /// Generates and uploads the deterministic volume.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let size = NOISE_SIZE as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render cloud noise"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            noise_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { view }
    }

    /// The view bound by the cloud pass.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
}

#[cfg(test)]
mod tests {
    use super::{NOISE_SIZE, noise_bytes};

    #[test]
    fn the_volume_has_the_expected_size_and_spread() {
        let bytes = noise_bytes();
        assert_eq!(bytes.len(), NOISE_SIZE * NOISE_SIZE * NOISE_SIZE * 4);
        let channel = |index: usize| -> Vec<f32> {
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|texel| texel[index] as f32 / 255.0)
                .collect()
        };
        let reds = channel(0);
        let mean = reds.iter().sum::<f32>() / reds.len() as f32;
        let variance = reds
            .iter()
            .map(|value| (value - mean) * (value - mean))
            .sum::<f32>()
            / reds.len() as f32;
        assert!((mean - 0.5).abs() < 0.05, "field mean {mean}");
        assert!(variance.sqrt() > 0.1, "field is too flat: {variance}");
        // The alpha weather field varies over large regions so the shader
        // can raise and lower coverage; a constant alpha would reintroduce
        // the repeated-tile look.
        let alphas = channel(3);
        let alpha_mean = alphas.iter().sum::<f32>() / alphas.len() as f32;
        let alpha_variance = alphas
            .iter()
            .map(|value| (value - alpha_mean) * (value - alpha_mean))
            .sum::<f32>()
            / alphas.len() as f32;
        assert!((alpha_mean - 0.5).abs() < 0.08, "weather mean {alpha_mean}");
        assert!(
            alpha_variance.sqrt() > 0.15,
            "weather is too flat: {alpha_variance}"
        );
    }

    #[test]
    fn the_volume_is_deterministic() {
        assert_eq!(noise_bytes(), noise_bytes());
    }
}
