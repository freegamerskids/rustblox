//! A wgpu backend for the immutable render snapshot.
//!
//! The backend is surface-agnostic: it owns HDR offscreen targets and a
//! depth buffer, renders the opaque and transparent passes, the sun shadow
//! map and the fixed post-effect chain, then either returns tightly packed
//! RGBA8 pixels ([`GpuRenderer::render_to_rgba`](crate::gpu::GpuRenderer::render_to_rgba)) or blits into a host texture
//! or window surface ([`GpuRenderer::render_to_view`](crate::gpu::GpuRenderer::render_to_view),
//! [`GpuRenderer::render_to_surface`](crate::gpu::GpuRenderer::render_to_surface)).
//!
//! Every shader is authored for this crate from `docs/spec/rendering.md`.
//! The numeric model and the fallbacks that the snapshot does not carry are
//! recorded in the implementation notes at the end of that spec.
//!
//! The module is behind the default-on `gpu` crate feature. wgpu compiles
//! without a GPU adapter; only [`GpuRenderer::new`](crate::gpu::GpuRenderer::new) and the ignored GPU test
//! need one.

mod math;
mod mesh_cache;
mod overlay;
mod pipelines;
mod renderer;
mod shaders;
mod targets;
mod texture_cache;
mod uniforms;

pub use overlay::{
    ImageHandle, OverlayBorderStrokePosition, OverlayClip, OverlayClipCommand, OverlayClipId,
    OverlayClipShape, OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayError,
    OverlayFrame, OverlayGradient, OverlayGradientKind, OverlayGradientPaint, OverlayImage,
    OverlayLineJoin, OverlayMark, OverlayPass, OverlayRect, OverlayRotatedRect, OverlayStroke,
    OverlayStrokeSizing, OverlaySubmission, OverlayText, OverlayTextDirection, OverlayTextRun,
    OverlayTextStroke, OverlayTextStyle, OverlayTextures, OverlayTileMode,
};
pub use renderer::GpuRenderer;

/// Why a GPU setup or render operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuError {
    /// A render target size was zero.
    InvalidSize {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
    },
    /// No adapter matched the request.
    Adapter(String),
    /// The adapter refused the device request.
    Device(String),
    /// The surface could not provide a texture.
    Surface(String),
    /// The renderer has no targets yet.
    TargetsUnavailable,
    /// The readback buffer could not be mapped.
    Readback(String),
    /// The 2D overlay pass failed.
    Overlay(String),
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSize { width, height } => {
                write!(formatter, "render target size {width}x{height} is empty")
            }
            Self::Adapter(message) => write!(formatter, "no suitable GPU adapter: {message}"),
            Self::Device(message) => write!(formatter, "GPU device request failed: {message}"),
            Self::Surface(message) => write!(formatter, "surface error: {message}"),
            Self::TargetsUnavailable => write!(formatter, "no render targets are allocated"),
            Self::Readback(message) => write!(formatter, "readback failed: {message}"),
            Self::Overlay(message) => write!(formatter, "overlay failed: {message}"),
        }
    }
}

impl From<OverlayError> for GpuError {
    fn from(error: OverlayError) -> Self {
        Self::Overlay(error.to_string())
    }
}

impl std::error::Error for GpuError {}

/// Device selection options for [`request_device`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuOptions {
    /// Debug label applied to the instance, adapter and device request.
    pub label: String,
    /// Adapter power preference.
    pub power_preference: wgpu::PowerPreference,
    /// Accept a software or fallback adapter when no hardware one matches.
    pub force_fallback_adapter: bool,
}

impl Default for GpuOptions {
    fn default() -> Self {
        Self {
            label: "rbx-render".to_owned(),
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
        }
    }
}

/// Requests a wgpu instance, adapter, device and queue.
///
/// This never touches a surface, so it works headless. A host that owns a
/// window creates the surface from its own instance adapter; the renderer
/// only needs the final [`GpuRenderer::new`](crate::gpu::GpuRenderer::new) device and queue.
pub async fn request_device(options: &GpuOptions) -> Result<(wgpu::Device, wgpu::Queue), GpuError> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: options.power_preference,
            force_fallback_adapter: options.force_fallback_adapter,
            ..Default::default()
        })
        .await
        .map_err(|error| GpuError::Adapter(error.to_string()))?;
    let descriptor = wgpu::DeviceDescriptor {
        label: Some(&options.label),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        default_queue: wgpu::QueueDescriptor {
            label: Some("rbx-render queue"),
        },
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    };
    adapter
        .request_device(&descriptor)
        .await
        .map_err(|error| GpuError::Device(error.to_string()))
}

/// Blocking convenience wrapper around [`request_device`].
pub fn open_default_device(options: &GpuOptions) -> Result<(wgpu::Device, wgpu::Queue), GpuError> {
    pollster::block_on(request_device(options))
}

/// Configures a window surface with the adapter's default settings.
///
/// The default format may be sRGB or linear; the final blit handles both.
pub fn configure_surface(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> Result<wgpu::SurfaceConfiguration, GpuError> {
    let config = surface
        .get_default_config(adapter, width, height)
        .ok_or_else(|| GpuError::Surface("the surface has no supported format".to_owned()))?;
    surface.configure(device, &config);
    Ok(config)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rbx_math::{CFrame, Color3, Vector2, Vector3};

    use super::{GpuError, GpuOptions, GpuRenderer, open_default_device};
    use crate::{
        Bounds, Camera, FrameInput, Geometry, Lighting, PartShape, QualityLevel, RenderId, Scene,
        ScenePart, Technology, TerrainDraw, TerrainMeshData, TerrainVertex,
    };

    #[test]
    fn default_options_request_high_performance() {
        let options = GpuOptions::default();
        assert_eq!(
            options.power_preference,
            wgpu::PowerPreference::HighPerformance
        );
        assert!(!options.force_fallback_adapter);
    }

    #[test]
    fn invalid_size_is_reported() {
        let error = GpuError::InvalidSize {
            width: 0,
            height: 10,
        };
        assert!(error.to_string().contains("0x10"));
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_a_lit_cube_offscreen() {
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored GPU render test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(64.0, 64.0))
        };
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Cube".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(2.0, 2.0, 2.0),
            },
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![part],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::ShadowMap,
                ..Lighting::default()
            },
            quality: QualityLevel(14),
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, 64, 64)
            .expect("offscreen render succeeds");
        assert_eq!(pixels.len(), 64 * 64 * 4);
        let alpha = pixels[((32 * 64) + 32) * 4 + 3];
        assert_eq!(alpha, 255, "the display pass writes opaque alpha");
        let center = pixel_luminance(&pixels, 64, 32, 32);
        let corner = pixel_luminance(&pixels, 64, 2, 2);
        assert!(center > 0.05, "the lit cube is not black: {center}");
        assert!(
            (center - corner).abs() > 0.01,
            "the cube differs from the sky background"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_post_effects_and_transparency() {
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored post-effect test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(48.0, 48.0))
        };
        let block = |id: u64, x: f32, material: crate::Material, transparency: f32| ScenePart {
            id: RenderId(id),
            path: format!("Workspace.Part{id}"),
            cframe: CFrame::new(x, 0.0, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(2.0, 2.0, 2.0),
            },
            appearance: crate::Appearance {
                material,
                transparency,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![
                    ScenePart {
                        id: RenderId(1),
                        path: "Workspace.Cube".to_owned(),
                        cframe: CFrame::IDENTITY,
                        geometry: Geometry::Primitive {
                            shape: PartShape::Block,
                            size: Vector3::new(2.0, 2.0, 2.0),
                        },
                        ..ScenePart::default()
                    },
                    block(2, 3.0, crate::Material::Glass, 0.0),
                    block(3, -3.0, crate::Material::ForceField, 0.0),
                ],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::Future,
                ..Lighting::default()
            },
            quality: QualityLevel(21),
            post_effects: vec![
                crate::PostEffect::DepthOfField(crate::DepthOfField {
                    focus_distance: 5.0,
                    in_focus_radius: 2.0,
                    ..crate::DepthOfField::default()
                }),
                crate::PostEffect::Blur(crate::Blur { size: 4.0 }),
                crate::PostEffect::Bloom(crate::Bloom::default()),
                crate::PostEffect::SunRays(crate::SunRays::default()),
                crate::PostEffect::ColorGrading(crate::ColorGrading {
                    tonemapper_preset: crate::TonemapperPreset::Retro,
                }),
                crate::PostEffect::ColorCorrection(crate::ColorCorrection {
                    saturation: 0.2,
                    ..crate::ColorCorrection::default()
                }),
            ],
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, 48, 48)
            .expect("post-effect render succeeds");
        assert_eq!(pixels.len(), 48 * 48 * 4);
        assert_eq!(pixels[3], 255);

        // Aim the camera at the sun so the sun-ray pass has an on-screen sun.
        let sun = snapshot.lighting.celestial.sun_direction;
        let sky_camera = Camera {
            cframe: CFrame::look_at(Vector3::ZERO, sun),
            ..Camera::with_viewport(Vector2::new(32.0, 32.0))
        };
        let sky_input = FrameInput {
            camera: Some(sky_camera),
            quality: QualityLevel(21),
            post_effects: vec![crate::PostEffect::SunRays(crate::SunRays {
                intensity: 0.8,
                spread: 0.5,
            })],
            ..FrameInput::default()
        };
        let sky_snapshot = sky_input.build().expect("camera present");
        let sky_pixels = renderer
            .render_to_rgba(&sky_snapshot, 32, 32)
            .expect("sun-ray render succeeds");
        assert_eq!(sky_pixels.len(), 32 * 32 * 4);
        assert!(pixel_luminance(&sky_pixels, 32, 16, 16) > 0.1);
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_filled_terrain() {
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored terrain test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 6.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(48.0, 48.0))
        };
        let green = Color3::from_rgb(106.0, 127.0, 63.0);
        let vertices = vec![
            TerrainVertex {
                position: Vector3::new(-8.0, -2.0, -8.0),
                normal: Vector3::Y_AXIS,
                color: green,
            },
            TerrainVertex {
                position: Vector3::new(-8.0, -2.0, 8.0),
                normal: Vector3::Y_AXIS,
                color: green,
            },
            TerrainVertex {
                position: Vector3::new(8.0, -2.0, 8.0),
                normal: Vector3::Y_AXIS,
                color: green,
            },
            TerrainVertex {
                position: Vector3::new(8.0, -2.0, -8.0),
                normal: Vector3::Y_AXIS,
                color: green,
            },
        ];
        let mesh = TerrainMeshData {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
        };
        let terrain = TerrainDraw {
            key: 1,
            mesh: Arc::new(mesh),
            water: false,
            opacity: 1.0,
            bounds: Bounds::new(Vector3::new(-8.0, -2.0, -8.0), Vector3::new(8.0, -2.0, 8.0)),
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                terrain: vec![terrain],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::ShadowMap,
                ..Lighting::default()
            },
            quality: QualityLevel(14),
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, 48, 48)
            .expect("terrain render succeeds");
        let center = pixel_luminance(&pixels, 48, 24, 30);
        let sky = pixel_luminance(&pixels, 48, 24, 4);
        assert!(center > 0.05, "the terrain is black: {center}");
        assert!(
            (center - sky).abs() > 0.01,
            "the terrain does not differ from the sky: {center} vs {sky}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_a_normal_mapped_surface() {
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored normal-map test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(48.0, 48.0))
        };
        let part = |surface: Option<crate::SurfaceMaps>| ScenePart {
            id: RenderId(1),
            path: "Workspace.NormalMapped".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(4.0, 4.0, 1.0),
            },
            surface,
            ..ScenePart::default()
        };
        let normal_map =
            crate::TextureData::new(1, 1, vec![255, 0, 255, 255]).expect("one-pixel normal map");
        let surface = crate::SurfaceMaps {
            normal: Some(Arc::new(normal_map)),
            ..crate::SurfaceMaps::default()
        };
        let mut render = |part: ScenePart| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts: vec![part],
                    ..Scene::default()
                },
                lighting: Lighting {
                    technology: Technology::Future,
                    ..Lighting::default()
                },
                quality: QualityLevel(21),
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 48, 48)
                .expect("normal-map render succeeds")
        };
        let flat = render(part(None));
        let mapped = render(part(Some(surface)));
        let flat_center = pixel_luminance(&flat, 48, 24, 24);
        let mapped_center = pixel_luminance(&mapped, 48, 24, 24);
        assert!(
            (flat_center - mapped_center).abs() > 0.02,
            "the tangent-space normal did not change the shading: {flat_center} vs {mapped_center}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_a_terrain_shadow() {
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored terrain-shadow test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(10.0, 10.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(48.0, 48.0))
        };
        let green = Color3::from_rgb(106.0, 127.0, 63.0);
        let vertices =
            [(-10.0, -10.0), (-10.0, 10.0), (10.0, 10.0), (10.0, -10.0)].map(|(x, z)| {
                TerrainVertex {
                    position: Vector3::new(x, 0.0, z),
                    normal: Vector3::Y_AXIS,
                    color: green,
                }
            });
        let terrain = TerrainDraw {
            key: 1,
            mesh: Arc::new(TerrainMeshData {
                vertices: vertices.to_vec(),
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            water: false,
            opacity: 1.0,
            bounds: Bounds::new(
                Vector3::new(-10.0, 0.0, -10.0),
                Vector3::new(10.0, 0.0, 10.0),
            ),
        };
        let block = |cast_shadow: bool| ScenePart {
            id: RenderId(2),
            path: "Workspace.Caster".to_owned(),
            cframe: CFrame::new(0.0, 3.0, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(2.0, 2.0, 2.0),
            },
            appearance: crate::Appearance {
                cast_shadow,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let mut render = |cast_shadow: bool| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts: vec![block(cast_shadow)],
                    terrain: vec![terrain.clone()],
                    ..Scene::default()
                },
                lighting: Lighting {
                    technology: Technology::ShadowMap,
                    clock_time: 12.0,
                    geographic_latitude: 0.0,
                    ..Lighting::default()
                },
                quality: QualityLevel(14),
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 48, 48)
                .expect("terrain-shadow render succeeds")
        };
        let lit = render(false);
        let shadowed = render(true);
        let total: fn(&[u8]) -> f32 = |pixels| {
            (0..48 * 48)
                .map(|index| pixel_luminance(pixels, 48, index % 48, index / 48))
                .sum()
        };
        assert!(
            total(&shadowed) < total(&lit) - 0.5,
            "terrain did not receive the caster's shadow: {} vs {}",
            total(&shadowed),
            total(&lit)
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_a_highlight() {
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored highlight test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(32.0, 32.0))
        };
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Highlighted".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(4.0, 4.0, 4.0),
            },
            ..ScenePart::default()
        };
        let highlight = crate::Highlight {
            id: RenderId(9),
            fill_color: Color3::from_rgb(255.0, 0.0, 0.0),
            fill_transparency: 0.0,
            outline_color: Color3::from_rgb(255.0, 255.0, 0.0),
            outline_transparency: 0.0,
            depth_mode: crate::HighlightDepthMode::AlwaysOnTop,
            line_thickness: 2.0,
            ..crate::Highlight::default()
        };
        let mut render = |with_highlight: bool| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts: vec![part.clone()],
                    highlights: if with_highlight {
                        vec![highlight]
                    } else {
                        Vec::new()
                    },
                    highlight_targets: if with_highlight {
                        vec![crate::HighlightTargets {
                            highlight: RenderId(9),
                            targets: vec![RenderId(1)],
                        }]
                    } else {
                        Vec::new()
                    },
                    ..Scene::default()
                },
                lighting: Lighting {
                    technology: Technology::ShadowMap,
                    ..Lighting::default()
                },
                quality: QualityLevel(14),
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 32, 32)
                .expect("highlight render succeeds")
        };
        let plain = render(false);
        let highlighted = render(true);
        let red = |pixels: &[u8]| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[0] > pixel[1].saturating_add(40))
                .count()
        };
        assert!(red(&plain) < red(&highlighted));
        assert!(
            red(&highlighted) > 64,
            "the highlight fill covered no pixels"
        );
    }

    fn pixel_luminance(pixels: &[u8], width: usize, x: usize, y: usize) -> f32 {
        let index = (y * width + x) * 4;
        0.2126 * pixels[index] as f32 / 255.0
            + 0.7152 * pixels[index + 1] as f32 / 255.0
            + 0.0722 * pixels[index + 2] as f32 / 255.0
    }
}
