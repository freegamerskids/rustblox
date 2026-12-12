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

mod clouds;
mod local_shadow;
mod math;
mod mesh_cache;
mod overlay;
mod pipelines;
mod renderer;
mod shaders;
mod sky;
mod ssao;
mod targets;
mod texture_cache;
mod uniforms;
mod volumes;
mod world_gui;

pub use overlay::{
    ImageHandle, OverlayBorderStrokePosition, OverlayClip, OverlayClipCommand, OverlayClipId,
    OverlayClipShape, OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayError,
    OverlayFrame, OverlayGradient, OverlayGradientKind, OverlayGradientPaint, OverlayImage,
    OverlayLineJoin, OverlayMark, OverlayPass, OverlayRect, OverlayResample, OverlayRotatedRect,
    OverlayStroke, OverlayStrokeSizing, OverlaySubmission, OverlayText, OverlayTextDirection,
    OverlayTextRun, OverlayTextStroke, OverlayTextStyle, OverlayTextures, OverlayTileMode,
};
pub use renderer::GpuRenderer;
pub use world_gui::{WorldGuiContent, WorldGuiItem, WorldGuiSubmission};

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

/// Serialises GPU tests inside one test binary.
///
/// Each ignored test creates its own device; a driver that limits concurrent
/// device creation can crash the process when the default test harness runs
/// them in parallel. The lock keeps the ignored suite green with the default
/// thread count without changing the tests themselves.
#[cfg(test)]
pub(crate) fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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
    use std::io::Cursor;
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
        let _guard = super::test_guard();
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
        let _guard = super::test_guard();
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
        let _guard = super::test_guard();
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
                material: crate::Material::Grass,
            },
            TerrainVertex {
                position: Vector3::new(-8.0, -2.0, 8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
            },
            TerrainVertex {
                position: Vector3::new(8.0, -2.0, 8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
            },
            TerrainVertex {
                position: Vector3::new(8.0, -2.0, -8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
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
    fn light_grid_reaches_terrain() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the terrain light-grid test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 6.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(48.0, 48.0))
        };
        let green = Color3::new(1.0, 1.0, 1.0);
        let vertices = vec![
            TerrainVertex {
                position: Vector3::new(-8.0, -2.0, -8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
            },
            TerrainVertex {
                position: Vector3::new(-8.0, -2.0, 8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
            },
            TerrainVertex {
                position: Vector3::new(8.0, -2.0, 8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
            },
            TerrainVertex {
                position: Vector3::new(8.0, -2.0, -8.0),
                normal: Vector3::Y_AXIS,
                color: green,
                material: crate::Material::Grass,
            },
        ];
        let terrain = TerrainDraw {
            key: 1,
            mesh: Arc::new(TerrainMeshData {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            water: false,
            opacity: 1.0,
            bounds: Bounds::new(Vector3::new(-8.0, -2.0, -8.0), Vector3::new(8.0, -2.0, 8.0)),
        };
        let light = crate::LocalLight {
            id: RenderId(7),
            kind: crate::LocalLightKind::Point,
            cframe: CFrame::from_position(Vector3::new(0.0, 1.0, 0.0)),
            color: Color3::new(1.0, 0.0, 0.0),
            brightness: 8.0,
            range: 20.0,
            ..crate::LocalLight::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                terrain: vec![terrain],
                lights: vec![light],
                ..Scene::default()
            },
            lighting: black_room_lighting(),
            quality: QualityLevel(21),
            light_grid: crate::LightGridSettings {
                enabled: true,
                ..crate::LightGridSettings::default()
            },
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        assert!(snapshot.light_grid.is_some());
        let pixels = renderer
            .render_to_rgba(&snapshot, 48, 48)
            .expect("terrain grid render succeeds");
        let center = patch_mean(&pixels, 48, 24, 30, 3);
        assert!(
            center[0] > center[1] + 5.0 && center[0] > center[2] + 5.0,
            "the red light must reach the terrain: {center:?}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_a_normal_mapped_surface() {
        let _guard = super::test_guard();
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
        let _guard = super::test_guard();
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
                    material: crate::Material::Grass,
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
        let _guard = super::test_guard();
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

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn neon_outshines_diffuse_and_follows_the_reference_tonemap() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored neon test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(64.0, 64.0))
        };
        let color = Color3::from_rgb(230.0, 40.0, 25.0);
        let lighting = Lighting {
            technology: Technology::Compatibility,
            ambient: Color3::new(0.5, 0.5, 0.5),
            global_shadows: false,
            clock_time: 12.0,
            geographic_latitude: 0.0,
            ..Lighting::default()
        };
        let measure = |renderer: &mut GpuRenderer, lighting: Lighting, quality: QualityLevel| {
            let pixels = render_material_block(
                renderer,
                camera,
                crate::Material::Neon,
                color,
                lighting,
                quality,
            );
            mean_linear(&pixels, 64, 26, 26, 12)
        };
        let neon = measure(&mut renderer, lighting, QualityLevel(10));

        // Neon is unlit: the gamma-2-decoded `Color * 2` is the radiance, and
        // the display pass maps every channel with the reference curve.
        // `mean_linear` decodes the sRGB output, so it reads the curve's value
        // directly.
        let neutral_fog = 1.0 - crate::lighting::Fog::default().factor(10.0);
        for (index, channel) in [color.r, color.g, color.b].iter().enumerate() {
            let expected = crate::post::reference_tonemap(2.0 * channel * channel * neutral_fog);
            assert!(
                (neon[index] - expected).abs() < 4.0e-3,
                "Neon channel {index} is {} not the reference tonemap {expected}",
                neon[index]
            );
        }

        let diffuse = {
            let pixels = render_material_block(
                &mut renderer,
                camera,
                crate::Material::Plastic,
                color,
                lighting,
                QualityLevel(10),
            );
            mean_linear(&pixels, 64, 26, 26, 12)
        };
        let neon_luminance = linear_luminance(neon);
        let diffuse_luminance = linear_luminance(diffuse);
        assert!(
            neon_luminance > diffuse_luminance * 1.2,
            "neon luminance {neon_luminance} should exceed diffuse {diffuse_luminance} by 20%"
        );

        // Exposure scales the HDR radiance before the curve, so each
        // channel's displayed value equals the curve at the scaled radiance.
        for exposure in [-1.0_f32, 1.0] {
            let exposed = measure(
                &mut renderer,
                Lighting {
                    exposure_compensation: exposure,
                    ..lighting
                },
                QualityLevel(10),
            );
            let scale = crate::post::exposure_scale(exposure);
            for (index, channel) in [color.r, color.g, color.b].iter().enumerate() {
                let expected =
                    crate::post::reference_tonemap(2.0 * channel * channel * neutral_fog * scale);
                assert!(
                    (exposed[index] - expected).abs() < 4.0e-3,
                    "exposure {exposure} Neon channel {index} is {} not {expected}",
                    exposed[index]
                );
            }
            // The reference tone curve is per channel, so raising exposure
            // desaturates an overbright self-lit colour toward white.
            if exposure > 0.0 {
                assert!(
                    exposed[1] / exposed[0] > (color.g * color.g) / (color.r * color.r),
                    "exposure {exposure} must roll the green channel up: {exposed:?}"
                );
            }
        }

        // The quality table may cap the lighting tier, but an unlit Neon
        // surface emits the same radiance at every tier.
        let low_tier = measure(
            &mut renderer,
            Lighting {
                technology: Technology::Future,
                ..lighting
            },
            QualityLevel(1),
        );
        let high_tier = measure(
            &mut renderer,
            Lighting {
                technology: Technology::Future,
                ..lighting
            },
            QualityLevel(21),
        );
        for (index, (low, high)) in low_tier.iter().zip(high_tier.iter()).enumerate() {
            assert!(
                (low - high).abs() < 2.0 / 255.0,
                "Neon channel {index} changed with the quality tier: {low} vs {high}"
            );
        }
        println!(
            "neon mean linear {neon:?} (luminance {neon_luminance}), diffuse mean {diffuse:?} (luminance {diffuse_luminance})"
        );
    }

    /// A saturated emissive block whose *luminance* is below the default
    /// threshold but whose maximum channel is far above it. The reference's
    /// `DownSampleGjoelFS` keys the bright pass on the maximum channel, so the
    /// block blooms even though a luminance threshold would suppress it.
    fn bloom_test_frame(camera: Camera, color: Color3, bloom: Option<crate::Bloom>) -> FrameInput {
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.BloomEmissive".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(6.0, 6.0, 1.0),
            },
            appearance: crate::Appearance {
                material: crate::Material::Neon,
                color,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![part],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::Compatibility,
                ambient: Color3::new(0.5, 0.5, 0.5),
                global_shadows: false,
                clock_time: 12.0,
                geographic_latitude: 0.0,
                ..Lighting::default()
            },
            quality: QualityLevel(10),
            post_effects: bloom.map(crate::PostEffect::Bloom).into_iter().collect(),
            ..FrameInput::default()
        }
    }

    /// The emission radiance of a `Neon` block at the test camera's distance.
    fn neon_test_radiance(color: Color3) -> [f32; 3] {
        let fog = 1.0 - crate::lighting::Fog::default().factor(10.0);
        [
            2.0 * color.r * color.r * fog,
            2.0 * color.g * color.g * fog,
            2.0 * color.b * color.b * fog,
        ]
    }

    fn write_capture(name: &str, pixels: &[u8], width: u32, height: u32) {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/bloom");
        std::fs::create_dir_all(&directory).expect("bloom capture directory");
        let path = directory.join(name);
        std::fs::write(&path, encode_png(pixels, width, height)).expect("capture written");
        println!("wrote {}", path.display());
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes bloom captures to target/headless/bloom"]
    fn bloom_layer_model_uses_the_reference_bright_pass() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored bloom test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 128_u32;
        let height = 128_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        // `Color3::from_rgb` normalises to [0, 1]; the block's emission is
        // `2 * colour^2` after fog, so the blue channel reaches ~2.0 while
        // the luminance stays below 0.95.
        let color = Color3::from_rgb(40.0, 90.0, 255.0);
        let radiance = neon_test_radiance(color);
        let luminance = 0.2126 * radiance[0] + 0.7152 * radiance[1] + 0.0722 * radiance[2];
        let peak = radiance[0].max(radiance[1]).max(radiance[2]);
        let default_bloom = crate::Bloom::default();
        assert!(
            luminance < default_bloom.threshold && peak > default_bloom.threshold,
            "the test colour must split the luminance and max-channel thresholds: luminance {luminance}, peak {peak}"
        );
        assert!(
            default_bloom.bright_weight(Color3::new(radiance[0], radiance[1], radiance[2])) > 0.4,
            "the max-channel bright pass must admit the saturated emission"
        );
        let render = |renderer: &mut GpuRenderer, bloom: Option<crate::Bloom>| {
            let input = bloom_test_frame(camera, color, bloom);
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, width, height)
                .expect("bloom render succeeds")
        };
        let off = render(&mut renderer, None);
        let on = render(&mut renderer, Some(default_bloom));
        let wide = render(
            &mut renderer,
            Some(crate::Bloom {
                intensity: 1.0,
                ..default_bloom
            }),
        );
        let above_peak = render(
            &mut renderer,
            Some(crate::Bloom {
                threshold: 4.0,
                ..default_bloom
            }),
        );
        let zero_intensity = render(
            &mut renderer,
            Some(crate::Bloom {
                intensity: 0.0,
                ..default_bloom
            }),
        );

        // The block is the only blue-dominant surface; everything else is sky.
        let is_block = |pixels: &[u8], x: usize, y: usize| {
            let pixel = pixel_rgba(pixels, width as usize, x, y);
            pixel[2] > pixel[1].saturating_add(40) && pixel[2] > pixel[0].saturating_add(40)
        };
        let halo = |pixels: &[u8]| {
            let mut count = 0_usize;
            let mut max_delta = 0_u8;
            for y in 0..height as usize {
                for x in 0..width as usize {
                    if is_block(&off, x, y) {
                        continue;
                    }
                    let base = pixel_rgba(&off, width as usize, x, y);
                    let lit = pixel_rgba(pixels, width as usize, x, y);
                    let delta = lit
                        .iter()
                        .take(3)
                        .zip(base.iter().take(3))
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or(0);
                    if delta > 2 {
                        count += 1;
                        max_delta = max_delta.max(delta);
                    }
                }
            }
            (count, max_delta)
        };
        let (halo_on, max_on) = halo(&on);
        let (halo_wide, max_wide) = halo(&wide);
        write_capture("emissive-bloom-off.png", &off, width, height);
        write_capture("emissive-bloom-on.png", &on, width, height);
        assert!(
            halo_wide > 500 && max_wide > 4,
            "the reference bright pass did not bloom the saturated emission: default {halo_on}/{max_on}, intensity 1 {halo_wide}/{max_wide}"
        );
        assert!(
            halo_on > 0,
            "the default intensity should still light outside the block: {halo_on} pixels"
        );
        assert_eq!(
            above_peak, off,
            "a threshold above the peak must leave the frame byte-identical"
        );
        assert_eq!(
            zero_intensity, off,
            "Intensity = 0 must leave the frame byte-identical"
        );
        // The centre receives the scene plus the bloom layer, so it can only
        // get brighter, and a stronger intensity cannot reduce it.
        let centre_off = mean_linear(&off, width as usize, 60, 60, 8);
        let centre_on = mean_linear(&on, width as usize, 60, 60, 8);
        let centre_wide = mean_linear(&wide, width as usize, 60, 60, 8);
        assert!(
            linear_luminance(centre_on) > linear_luminance(centre_off),
            "bloom must add energy at the emissive centre: {centre_on:?} vs {centre_off:?}"
        );
        assert!(
            linear_luminance(centre_wide) > linear_luminance(centre_on),
            "a higher intensity must raise the bloom layer: {centre_wide:?} vs {centre_on:?}"
        );
        println!(
            "bloom halo pixels default {halo_on}/{max_on}, intensity 1 {halo_wide}/{max_wide}, centre linear off {centre_off:?} on {centre_on:?}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes the colour-correction captures to target/headless/bloom"]
    fn color_correction_matrix_matches_the_reference_position() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored colour-correction test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 128_u32;
        let height = 128_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let color = Color3::from_rgb(230.0, 40.0, 25.0);
        let radiance = neon_test_radiance(color);
        let render = |renderer: &mut GpuRenderer, corrections: Vec<crate::ColorCorrection>| {
            let mut input = bloom_test_frame(camera, color, None);
            input.post_effects = corrections
                .into_iter()
                .map(crate::PostEffect::ColorCorrection)
                .collect();
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, width, height)
                .expect("colour-correction render succeeds")
        };
        let plain = render(&mut renderer, Vec::new());
        let neutral = render(&mut renderer, vec![crate::ColorCorrection::default()]);
        assert_eq!(
            neutral, plain,
            "a default ColorCorrectionEffect is the identity matrix"
        );
        let correction = crate::ColorCorrection {
            saturation: 2.0,
            contrast: 0.8,
            brightness: 0.05,
            tint: Color3::new(1.1, 0.9, 0.8),
            ..crate::ColorCorrection::default()
        };
        let corrected = render(&mut renderer, vec![correction]);
        let measured = mean_linear(&corrected, width as usize, 60, 60, 8);
        let matrix = crate::post::DisplayMatrix::from_correction(correction);
        let expected = crate::post::tonemap_with_matrix(
            Color3::new(radiance[0], radiance[1], radiance[2]),
            0.0,
            crate::TonemapperPreset::Default,
            matrix,
        );
        for (index, channel) in [expected.r, expected.g, expected.b].iter().enumerate() {
            let linear =
                srgb_decode_byte((channel.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8);
            assert!(
                (measured[index] - linear).abs() < 4.0e-3,
                "corrected channel {index} is {} not the post-curve matrix value {linear}",
                measured[index]
            );
        }
        // The old display-space formula computed the correction on sRGB
        // bytes; the extreme contrast makes the two positions visibly
        // different, which is the documented behaviour change. The sky pixel
        // is mid-tone, so neither path clamps it.
        let old_model = |pixels: &[u8], x: usize, y: usize| {
            let pixel = pixel_rgba(pixels, width as usize, x, y);
            let display = Color3::new(
                f32::from(pixel[0]) / 255.0,
                f32::from(pixel[1]) / 255.0,
                f32::from(pixel[2]) / 255.0,
            );
            let corrected = correction.apply(display);
            [
                (corrected.r * 255.0).round().clamp(0.0, 255.0) as u8,
                (corrected.g * 255.0).round().clamp(0.0, 255.0) as u8,
                (corrected.b * 255.0).round().clamp(0.0, 255.0) as u8,
            ]
        };
        let new_sky = pixel_rgba(&corrected, width as usize, 8, 8);
        let old_sky = old_model(&plain, 8, 8);
        assert!(
            (0..3).any(|index| new_sky[index].abs_diff(old_sky[index]) > 12),
            "the reference matrix position should differ from the display-space formula: new {new_sky:?} old {old_sky:?}"
        );
        let new_pixel = pixel_rgba(&corrected, width as usize, 64, 64);
        // Saturation = -1 collapses every output channel onto the luminance
        // row.
        let grey = render(
            &mut renderer,
            vec![crate::ColorCorrection {
                saturation: -1.0,
                ..crate::ColorCorrection::default()
            }],
        );
        let grey_pixel = pixel_rgba(&grey, width as usize, 64, 64);
        assert!(
            grey_pixel[0].abs_diff(grey_pixel[1]) <= 1
                && grey_pixel[1].abs_diff(grey_pixel[2]) <= 1,
            "Saturation = -1 must produce a neutral pixel: {grey_pixel:?}"
        );
        // An extreme positive saturation widens the red/green separation of
        // a red-dominant emission.
        let boosted = render(
            &mut renderer,
            vec![crate::ColorCorrection {
                saturation: 8.0,
                ..crate::ColorCorrection::default()
            }],
        );
        let plain_pixel = pixel_rgba(&plain, width as usize, 64, 64);
        let boosted_pixel = pixel_rgba(&boosted, width as usize, 64, 64);
        assert!(
            boosted_pixel[0].saturating_sub(boosted_pixel[1])
                > plain_pixel[0].saturating_sub(plain_pixel[1]),
            "Saturation = 8 must widen the channel separation: {boosted_pixel:?} vs {plain_pixel:?}"
        );
        write_capture("color-correction-extreme.png", &corrected, width, height);
        write_capture("color-correction-neutral.png", &neutral, width, height);
        write_capture("color-correction-grey.png", &grey, width, height);
        println!(
            "corrected centre {measured:?}, sky new {new_sky:?} old {old_sky:?}, new centre {new_pixel:?}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn highlight_fill_and_outline_respect_transparency() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored highlight-overlay test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(96.0, 96.0))
        };
        let plain = render_highlight_frame(&mut renderer, camera, None);
        let fill_only = render_highlight_frame(&mut renderer, camera, Some((0.0, 1.0, 3.0)));
        let fill_02 = render_highlight_frame(&mut renderer, camera, Some((0.2, 0.0, 3.0)));
        let fill_10 = render_highlight_frame(&mut renderer, camera, Some((1.0, 1.0, 3.0)));
        let outline_only = render_highlight_frame(&mut renderer, camera, Some((1.0, 0.0, 3.0)));
        let thickness_one = render_highlight_frame(&mut renderer, camera, Some((0.2, 0.0, 1.0)));

        let center = pixel_rgba(&plain, 96, 48, 48);
        assert_eq!(
            pixel_rgba(&fill_only, 96, 48, 48),
            [255, 60, 60, 255],
            "an opaque fill writes FillColor exactly"
        );
        assert_eq!(
            pixel_rgba(&fill_10, 96, 48, 48),
            center,
            "FillTransparency = 1 leaves the interior uncovered"
        );
        let blended = pixel_rgba(&fill_02, 96, 48, 48);
        for (index, (fill, backdrop)) in [255_u8, 60, 60].iter().zip(center.iter()).enumerate() {
            let expected = 0.8 * f32::from(*fill) + 0.2 * f32::from(*backdrop);
            assert!(
                (f32::from(blended[index]) - expected).abs() <= 2.0,
                "FillTransparency 0.2 channel {index}: got {}, expected {expected}",
                blended[index]
            );
        }
        assert!(
            blended[0] > center[0].saturating_add(30),
            "a 0.2-transparent fill must tint the interior: fill {blended:?} plain {center:?}"
        );

        let outline = |pixels: &[u8]| {
            color_bounds(pixels, 96, 96, |pixel| {
                pixel[0].abs_diff(255) <= 2
                    && pixel[1].abs_diff(220) <= 3
                    && pixel[2].abs_diff(80) <= 4
            })
        };
        let fill = |pixels: &[u8]| {
            color_bounds(pixels, 96, 96, |pixel| {
                pixel[0] > 120
                    && pixel[0] > pixel[1].saturating_add(40)
                    && pixel[0] > pixel[2].saturating_add(40)
            })
        };
        let fill_02_bounds = fill(&fill_02);
        let outline_02_bounds = outline(&fill_02);
        assert!(!fill_02_bounds.is_empty(), "the fill covers no pixels");
        assert!(
            !outline_02_bounds.is_empty(),
            "the outline covers no pixels at LineThickness 3"
        );
        assert!(
            outline_02_bounds.min_x < fill_02_bounds.min_x
                && outline_02_bounds.min_y < fill_02_bounds.min_y
                && outline_02_bounds.max_x > fill_02_bounds.max_x
                && outline_02_bounds.max_y > fill_02_bounds.max_y,
            "the outline must sit outside the silhouette: outline {outline_02_bounds:?} fill {fill_02_bounds:?}"
        );
        assert!(
            outline(&fill_only).is_empty(),
            "OutlineTransparency = 1 still drew the outline"
        );
        assert!(
            !outline(&outline_only).is_empty(),
            "OutlineTransparency = 0 must draw the outline even when the fill is invisible"
        );
        assert!(
            outline(&fill_10).is_empty(),
            "OutlineTransparency = 1 still drew the outline"
        );

        let fill_one_bounds = fill(&thickness_one);
        let outline_one_bounds = outline(&thickness_one);
        assert!(
            outline_one_bounds.count > 0,
            "the default LineThickness 1 outline covers no pixels"
        );
        assert!(
            outline_one_bounds.min_x < fill_one_bounds.min_x
                && outline_one_bounds.min_y < fill_one_bounds.min_y
                && outline_one_bounds.max_x > fill_one_bounds.max_x
                && outline_one_bounds.max_y > fill_one_bounds.max_y,
            "the LineThickness 1 outline is not outside the silhouette: outline {outline_one_bounds:?} fill {fill_one_bounds:?}"
        );
        println!(
            "highlight fill 0.2 pixel {blended:?}, plain {center:?}, outline pixels {} (thickness 3) and {} (thickness 1), bounds {outline_02_bounds:?}",
            outline_02_bounds.count, outline_one_bounds.count
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn glass_and_force_field_still_render_sanely() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored glass/force-field test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(64.0, 64.0))
        };
        let block = |id: u64, z: f32, material: crate::Material, color: Color3| ScenePart {
            id: RenderId(id),
            path: format!("Workspace.Part{id}"),
            cframe: CFrame::new(0.0, 0.0, z),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(6.0, 6.0, 6.0),
            },
            appearance: crate::Appearance {
                material,
                color,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let lighting = Lighting {
            technology: Technology::ShadowMap,
            ..Lighting::default()
        };
        let render = |renderer: &mut GpuRenderer, parts: Vec<ScenePart>| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts,
                    ..Scene::default()
                },
                lighting,
                quality: QualityLevel(14),
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 64, 64)
                .expect("glass render succeeds")
        };
        let sky = render(&mut renderer, Vec::new());
        let red = render(
            &mut renderer,
            vec![block(
                1,
                0.0,
                crate::Material::Neon,
                Color3::from_rgb(255.0, 0.0, 0.0),
            )],
        );
        let glass = render(
            &mut renderer,
            vec![block(
                1,
                0.0,
                crate::Material::Glass,
                Color3::new(0.8, 0.8, 0.8),
            )],
        );
        let glass_over_red = render(
            &mut renderer,
            vec![
                block(
                    1,
                    -2.0,
                    crate::Material::Neon,
                    Color3::from_rgb(255.0, 0.0, 0.0),
                ),
                block(2, 2.0, crate::Material::Glass, Color3::new(0.8, 0.8, 0.8)),
            ],
        );
        let force_field = render(
            &mut renderer,
            vec![block(
                1,
                0.0,
                crate::Material::ForceField,
                Color3::from_rgb(40.0, 200.0, 255.0),
            )],
        );
        let sky_pixel = pixel_rgba(&sky, 64, 32, 32);
        let red_pixel = pixel_rgba(&red, 64, 32, 32);
        let glass_pixel = pixel_rgba(&glass, 64, 32, 32);
        let blended_pixel = pixel_rgba(&glass_over_red, 64, 32, 32);
        let force_field_pixel = pixel_rgba(&force_field, 64, 32, 32);
        assert_ne!(glass_pixel, sky_pixel, "Glass disappeared over the sky");
        assert_eq!(blended_pixel[3], 255);
        assert!(
            blended_pixel[0] < red_pixel[0] && blended_pixel[2] > red_pixel[2],
            "Glass must blend with the red surface behind it: glass {blended_pixel:?} red {red_pixel:?}"
        );
        let force_linear = [
            srgb_decode_byte(force_field_pixel[0]),
            srgb_decode_byte(force_field_pixel[1]),
            srgb_decode_byte(force_field_pixel[2]),
        ];
        let sky_linear = [
            srgb_decode_byte(sky_pixel[0]),
            srgb_decode_byte(sky_pixel[1]),
            srgb_decode_byte(sky_pixel[2]),
        ];
        assert!(
            force_field_pixel[1] > sky_pixel[1]
                && force_field_pixel[2] > sky_pixel[2]
                && linear_luminance(force_linear) > linear_luminance(sky_linear),
            "ForceField must add colour over the sky: force field {force_field_pixel:?} sky {sky_pixel:?}"
        );
        println!(
            "glass {glass_pixel:?}, glass-over-red {blended_pixel:?}, red {red_pixel:?}, force field {force_field_pixel:?}, sky {sky_pixel:?}"
        );
    }

    /// Vertical stripes: one texel per stripe means the magnified stripes are
    /// smooth ramps, and the ball spans several of them.
    fn striped_floor_texture() -> Arc<crate::TextureData> {
        let mut rgba = Vec::with_capacity(128 * 128 * 4);
        for _y in 0..128 {
            for x in 0..128 {
                let value = if x % 2 == 0 { 235 } else { 55 };
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        Arc::new(crate::TextureData::new(128, 128, rgba).expect("stripe floor texture"))
    }

    fn floor_part(texture: Option<Arc<crate::TextureData>>) -> ScenePart {
        ScenePart {
            id: RenderId(1),
            path: "Workspace.Floor".to_owned(),
            cframe: CFrame::new(0.0, -0.5, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(60.0, 1.0, 60.0),
            },
            texture,
            appearance: crate::Appearance {
                material: crate::Material::SmoothPlastic,
                color: Color3::new(1.0, 1.0, 1.0),
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        }
    }

    fn ball_part(material: crate::Material, color: Color3, transparency: f32) -> ScenePart {
        ScenePart {
            id: RenderId(2),
            path: "Workspace.Ball".to_owned(),
            cframe: CFrame::new(0.0, 3.0, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Ball,
                size: Vector3::new(6.0, 6.0, 6.0),
            },
            appearance: crate::Appearance {
                material,
                color,
                transparency,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        }
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/glass/refraction-after.png"]
    fn glass_refracts_the_floor_within_its_silhouette() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored glass refraction test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 256_usize;
        let height = 256_usize;
        // The ball sits three studs above the floor; the camera looks past it
        // at the floor so every ball pixel has floor behind it.
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 12.0, 6.0), Vector3::new(0.0, 3.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(256.0, 256.0))
        };
        // No sun shadow map: the ball's shadow would darken the very floor the
        // glass transmits, and this test measures the stripe displacement.
        let lighting = Lighting {
            technology: Technology::ShadowMap,
            global_shadows: false,
            ..Lighting::default()
        };
        let floor_texture = striped_floor_texture();
        let render = |renderer: &mut GpuRenderer, parts: Vec<ScenePart>, delta: f32| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts,
                    ..Scene::default()
                },
                lighting,
                quality: QualityLevel(21),
                frame_delta: delta,
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 256, 256)
                .expect("glass refraction render succeeds")
        };
        let floor = render(
            &mut renderer,
            vec![floor_part(Some(Arc::clone(&floor_texture)))],
            0.0,
        );
        // An unlit black ball of the same size gives the silhouette mask: Neon
        // with a black colour emits nothing and has no specular highlight.
        let mask = render(
            &mut renderer,
            vec![
                floor_part(Some(Arc::clone(&floor_texture))),
                ball_part(crate::Material::Neon, Color3::new(0.0, 0.0, 0.0), 0.0),
            ],
            0.0,
        );
        let glass = render(
            &mut renderer,
            vec![
                floor_part(Some(Arc::clone(&floor_texture))),
                // A neutral tint keeps the transmitted floor neutral, so a
                // sky sample would be the only blue-dominant pixel.
                ball_part(crate::Material::Glass, Color3::new(1.0, 1.0, 1.0), 0.5),
            ],
            0.0,
        );
        let captures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/glass");
        std::fs::create_dir_all(&captures).expect("glass capture directory");
        let path = captures.join("refraction-after.png");
        std::fs::write(&path, encode_png(&glass, width as u32, height as u32))
            .expect("glass capture written");
        println!("wrote {}", path.display());
        // An opaque block half way between the camera and the ball: the glass
        // pass must not paint over it, which is what the manual depth test in
        // the shader is for.
        let occluder = ScenePart {
            id: RenderId(3),
            path: "Workspace.Occluder".to_owned(),
            cframe: CFrame::new(-0.75, 5.75, 5.25),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(1.5, 1.5, 1.5),
            },
            appearance: crate::Appearance {
                material: crate::Material::Neon,
                color: Color3::from_rgb(255.0, 0.0, 0.0),
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let occluded_floor = render(
            &mut renderer,
            vec![
                floor_part(Some(Arc::clone(&floor_texture))),
                occluder.clone(),
            ],
            0.0,
        );
        let occluded_glass = render(
            &mut renderer,
            vec![
                floor_part(Some(Arc::clone(&floor_texture))),
                occluder,
                ball_part(crate::Material::Glass, Color3::new(1.0, 1.0, 1.0), 0.5),
            ],
            0.0,
        );
        let mut occluder_pixels = 0;
        let mut covered = 0;
        for index in 0..width * height {
            let reference = &occluded_floor[index * 4..index * 4 + 4];
            if reference[0] < 200 || reference[1] > 60 {
                continue;
            }
            occluder_pixels += 1;
            let rendered = &occluded_glass[index * 4..index * 4 + 4];
            if rendered[0].abs_diff(reference[0]) > 2
                || rendered[1].abs_diff(reference[1]) > 2
                || rendered[2].abs_diff(reference[2]) > 2
            {
                covered += 1;
            }
        }
        assert!(
            occluder_pixels > 100,
            "the occluder covers too few pixels: {occluder_pixels}"
        );
        assert_eq!(
            covered, 0,
            "the glass pass painted {covered} of {occluder_pixels} occluder pixels"
        );
        let masked: Vec<bool> = (0..width * height)
            .map(|index| {
                let pixel = &mask[index * 4..index * 4 + 4];
                pixel[0] < 24 && pixel[1] < 24 && pixel[2] < 24
            })
            .collect();
        let silhouette_count = masked.iter().filter(|inside| **inside).count();
        assert!(
            silhouette_count > 2_000,
            "the glass ball covers too few pixels: {silhouette_count}"
        );
        // Erode by two pixels: the outermost glass ring reflects the sky at
        // grazing incidence, which is the Fresnel term doing its job.
        let solid: Vec<bool> = (0..width * height)
            .map(|index| {
                let x = index % width;
                let y = index / width;
                if x < 2 || y < 2 || x + 2 >= width || y + 2 >= height {
                    return false;
                }
                (-2_i64..=2).all(|dy| {
                    (-2_i64..=2).all(|dx| {
                        let sample = (index as i64 + dy * width as i64 + dx) as usize;
                        masked[sample]
                    })
                })
            })
            .collect();
        let solid_count = solid.iter().filter(|inside| **inside).count();
        assert!(
            solid_count > 1_000,
            "the eroded silhouette is too small: {solid_count}"
        );
        // The stripes must read through the glass: the silhouette's luminance
        // has to span a real range, with pixels near both ends.
        let luminance_at = |index: usize| -> f32 {
            let pixel = &glass[index * 4..index * 4 + 4];
            0.2126 * f32::from(pixel[0]) / 255.0
                + 0.7152 * f32::from(pixel[1]) / 255.0
                + 0.0722 * f32::from(pixel[2]) / 255.0
        };
        let mut darkest = 1.0_f32;
        let mut brightest = 0.0_f32;
        for (index, inside) in solid.iter().enumerate() {
            if !inside {
                continue;
            }
            let luminance = luminance_at(index);
            darkest = darkest.min(luminance);
            brightest = brightest.max(luminance);
        }
        let span = brightest - darkest;
        assert!(
            span > 0.08,
            "the glass ball shows no stripe contrast: {darkest}..{brightest}"
        );
        let mut dark = 0;
        let mut light = 0;
        let mut sky_bleed = 0;
        let mut bluest = 0_i16;
        for (index, inside) in solid.iter().enumerate() {
            if !inside {
                continue;
            }
            let luminance = luminance_at(index);
            if luminance < darkest + span * 0.2 {
                dark += 1;
            }
            if luminance > brightest - span * 0.2 {
                light += 1;
            }
            let pixel = &glass[index * 4..index * 4 + 4];
            // The sky above the floor's horizon is blue-dominant and bright;
            // counting it keeps a refraction that drags the sky across the
            // silhouette from passing as "the floor reads through".
            let blueness = i16::from(pixel[2]) - i16::from(pixel[0]);
            bluest = bluest.max(blueness);
            if blueness > 30 && luminance > 0.5 {
                sky_bleed += 1;
            }
        }
        assert!(
            sky_bleed * 20 <= solid_count,
            "the refraction pulled sky into the silhouette at {sky_bleed} of {solid_count} pixels (bluest {bluest})"
        );
        assert!(
            dark > 100,
            "the glass ball hides the floor stripes: {dark} dark pixels"
        );
        assert!(
            light > 100,
            "the glass ball hides the floor stripes: {light} light pixels"
        );
        // The glass must not touch a pixel outside its own silhouette. The
        // mask threshold drops the antialiased rim, so the ring within four
        // pixels of it is not counted either.
        let mut spill = 0;
        for y in 4..height - 4 {
            for x in 4..width - 4 {
                let index = y * width + x;
                let mut near_mask = false;
                for dy in -4_i64..=4 {
                    for dx in -4_i64..=4 {
                        let sample = (index as i64 + dy * width as i64 + dx) as usize;
                        near_mask |= masked[sample];
                    }
                }
                if near_mask {
                    continue;
                }
                let reference = &floor[index * 4..index * 4 + 4];
                let rendered = &glass[index * 4..index * 4 + 4];
                if (0..3).any(|channel| reference[channel].abs_diff(rendered[channel]) > 2) {
                    spill += 1;
                }
            }
        }
        assert_eq!(
            spill, 0,
            "the glass pass changed {spill} pixels outside the ball"
        );
        // Displacement: compare each mask row's stripe profile with the
        // unrefracted floor profile behind it. Refraction moves the stripes,
        // so the normalised profiles decorrelate.
        let mut displaced_rows = 0;
        let mut compared_rows = 0;
        let mut correlations: Vec<f32> = Vec::new();
        for y in 0..height {
            let columns: Vec<usize> = (0..width).filter(|x| masked[y * width + x]).collect();
            let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
                continue;
            };
            if last.saturating_sub(*first) < 40 {
                continue;
            }
            let start = first + 8;
            let end = last - 8;
            let profile = |pixels: &[u8], x: usize| -> f32 {
                let index = (y * width + x) * 4;
                0.2126 * f32::from(pixels[index]) / 255.0
                    + 0.7152 * f32::from(pixels[index + 1]) / 255.0
                    + 0.0722 * f32::from(pixels[index + 2]) / 255.0
            };
            // Normalise both rows to zero mean and unit deviation. A glass
            // that only tinted the floor would keep the normalised profile;
            // refraction moves it.
            let normalised = |pixels: &[u8]| -> Vec<f32> {
                let values: Vec<f32> = (start..end).map(|x| profile(pixels, x)).collect();
                let mean = values.iter().sum::<f32>() / values.len() as f32;
                let deviation = (values
                    .iter()
                    .map(|value| (value - mean) * (value - mean))
                    .sum::<f32>()
                    / values.len() as f32)
                    .sqrt();
                values
                    .iter()
                    .map(|value| (value - mean) / deviation.max(1.0e-5))
                    .collect()
            };
            let glass_profile = normalised(&glass);
            let floor_profile = normalised(&floor);
            let correlation = glass_profile
                .iter()
                .zip(&floor_profile)
                .map(|(left, right)| left * right)
                .sum::<f32>()
                / glass_profile.len() as f32;
            compared_rows += 1;
            correlations.push(correlation);
            if correlation < 0.8 {
                displaced_rows += 1;
            }
        }
        assert!(
            compared_rows > 20,
            "too few rows cross the ball: {compared_rows}"
        );
        let mean_correlation = correlations.iter().sum::<f32>() / correlations.len().max(1) as f32;
        correlations.sort_by(|left, right| left.total_cmp(right));
        let median = correlations[correlations.len() / 2];
        assert!(
            displaced_rows * 3 >= compared_rows,
            "the stripes through the glass are not displaced: {displaced_rows} of {compared_rows} rows decorrelate"
        );
        assert!(
            mean_correlation < 0.75 && median < 0.9,
            "the glass shows the undisplaced floor: mean correlation {mean_correlation}, median {median}"
        );
        println!(
            "glass refraction: {silhouette_count} silhouette pixels, {solid_count} solid, {dark} dark, {light} light, {sky_bleed} sky-ish (bluest {bluest}), {displaced_rows}/{compared_rows} rows decorrelate (mean {mean_correlation}, median {median})"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/glass/forcefield-*.png"]
    fn force_field_pattern_animates() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored force-field test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 256_usize;
        let height = 256_usize;
        // Close to the ball so the shell covers enough hexagons to measure.
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 9.0), Vector3::new(0.0, 3.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(256.0, 256.0))
        };
        let lighting = Lighting {
            technology: Technology::Future,
            ..Lighting::default()
        };
        let shell = || {
            vec![ball_part(
                crate::Material::ForceField,
                Color3::from_rgb(40.0, 200.0, 255.0),
                0.0,
            )]
        };
        let render = |renderer: &mut GpuRenderer, parts: Vec<ScenePart>, delta: f32| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts,
                    ..Scene::default()
                },
                lighting,
                quality: QualityLevel(21),
                frame_delta: delta,
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 256, 256)
                .expect("force-field render succeeds")
        };
        // A ball-free frame is the sky reference; the shell is every pixel the
        // ball changes.
        let sky = render(&mut renderer, Vec::new(), 0.0);
        let first = render(&mut renderer, shell(), 0.0);
        // Two frames half a second apart must move the highlight band.
        let second = render(&mut renderer, shell(), 0.5);
        let captures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/glass");
        std::fs::create_dir_all(&captures).expect("glass capture directory");
        for (name, pixels) in [("forcefield-0.png", &first), ("forcefield-1.png", &second)] {
            let path = captures.join(name);
            std::fs::write(&path, encode_png(pixels, width as u32, height as u32))
                .expect("force-field capture written");
            println!("wrote {}", path.display());
        }
        let mut shell_pixels = 0;
        let mut sum = 0.0_f64;
        let mut sum_squared = 0.0_f64;
        let mut animated = 0;
        for y in 0..height {
            for x in 0..width {
                let index = (y * width + x) * 4;
                let changed_from_sky =
                    (0..3).any(|channel| first[index + channel].abs_diff(sky[index + channel]) > 2);
                let changed = (0..3)
                    .any(|channel| first[index + channel].abs_diff(second[index + channel]) > 2);
                if changed {
                    animated += 1;
                }
                if changed_from_sky {
                    shell_pixels += 1;
                    let luminance = pixel_luminance(&first, width, x, y);
                    sum += f64::from(luminance);
                    sum_squared += f64::from(luminance) * f64::from(luminance);
                }
            }
        }
        assert!(
            shell_pixels > 1_000,
            "the force field covers too few pixels: {shell_pixels}"
        );
        let mean = sum / f64::from(shell_pixels);
        let variance = sum_squared / f64::from(shell_pixels) - mean * mean;
        assert!(
            variance > 1.0e-4,
            "the force field is a flat wash instead of a hex pattern (variance {variance})"
        );
        assert!(
            animated * 20 >= shell_pixels,
            "the force-field highlight band did not animate: {animated} of {shell_pixels} pixels changed"
        );
        println!(
            "force field: {shell_pixels} shell pixels, luminance variance {variance}, {animated} animated pixels"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/glass/detiling-after.png"]
    fn detiling_breaks_the_material_tile_repeat() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored detiling test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 250_usize;
        let height = 250_usize;
        // Straight-down orthographic view: 100 studs over 250 px, so a
        // four-stud material tile is exactly ten pixels on screen.
        let mut camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 50.0, 0.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(250.0, 250.0))
        };
        camera.projection_type = crate::ProjectionType::Orthographic;
        camera.orthographic_size = 100.0;
        camera.orthographic_mode = crate::OrthographicMode::Vertical;
        let mut checker = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4 {
            for x in 0..4 {
                let light = (x / 2 + y / 2) % 2 == 0;
                let value = if light { 255 } else { 0 };
                checker.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let color = Arc::new(crate::TextureData::new(4, 4, checker).expect("checker colour map"));
        // A MaterialVariant tiles the part's colour map with `StudsPerTile`
        // through the world-space planar projection.
        let maps = crate::MaterialMaps {
            studs_per_tile: 4.0,
            ..crate::MaterialMaps::default()
        };
        let floor = ScenePart {
            id: RenderId(1),
            path: "Workspace.Tiled".to_owned(),
            cframe: CFrame::new(0.0, -0.5, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(100.0, 1.0, 100.0),
            },
            texture: Some(color),
            appearance: crate::Appearance {
                material: crate::Material::SmoothPlastic,
                color: Color3::new(1.0, 1.0, 1.0),
                ..crate::Appearance::default()
            },
            material_maps: Some(maps),
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![floor],
                ..Scene::default()
            },
            lighting: Lighting {
                technology: Technology::ShadowMap,
                ..Lighting::default()
            },
            quality: QualityLevel(21),
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, 250, 250)
            .expect("detiled render succeeds");
        let luminance = |x: usize, y: usize| pixel_luminance(&pixels, width, x, y);
        let mut dark = 0;
        let mut light = 0;
        let mut darkest = 1.0_f32;
        let mut brightest = 0.0_f32;
        for y in 0..height {
            for x in 0..width {
                let value = luminance(x, y);
                darkest = darkest.min(value);
                brightest = brightest.max(value);
                if value < 0.25 {
                    dark += 1;
                }
                if value > 0.45 {
                    light += 1;
                }
            }
        }
        println!("detiling contrast: {darkest} .. {brightest}, {dark} dark, {light} light");
        let captures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/glass");
        std::fs::create_dir_all(&captures).expect("glass capture directory");
        let path = captures.join("detiling-after.png");
        std::fs::write(&path, encode_png(&pixels, width as u32, height as u32))
            .expect("detiling capture written");
        println!("wrote {}", path.display());
        assert!(
            dark > 1_000 && light > 1_000,
            "the checker colour map is missing: {dark} dark, {light} light"
        );
        // Ten pixels is exactly one four-stud tile. Without detiling the two
        // samples land on the same texel and agree to the byte.
        let period = 10;
        let mut mismatched = 0;
        let mut total = 0;
        for y in 4..height - 4 {
            for x in 4..width - period - 4 {
                let left = luminance(x, y);
                let shifted = luminance(x + period, y);
                total += 1;
                if (left - shifted).abs() > 0.1 {
                    mismatched += 1;
                }
            }
        }
        let fraction = mismatched as f32 / total as f32;
        assert!(
            fraction > 0.3,
            "the material tile still repeats every {period} px: only {fraction} of pixels differ"
        );
        println!("detiling: {fraction} of pixels differ from the tile-period neighbour");
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/glass/variant-override-after.png"]
    fn material_variant_maps_override_the_part_texture() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored variant test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 128_usize;
        let height = 128_usize;
        // Straight down, so the whole frame is the part's top face.
        let mut camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 40.0, 0.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(128.0, 128.0))
        };
        camera.projection_type = crate::ProjectionType::Orthographic;
        camera.orthographic_size = 40.0;
        camera.orthographic_mode = crate::OrthographicMode::Vertical;
        // A neutral grey stripe texture on the part itself: if the variant's
        // colour map were ignored, the render would stay colourless.
        let mut stripes = Vec::with_capacity(64 * 64 * 4);
        for _y in 0..64 {
            for x in 0..64 {
                let value = if (x / 4) % 2 == 0 { 210 } else { 90 };
                stripes.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let part_texture = Arc::new(crate::TextureData::new(64, 64, stripes).expect("stripe map"));
        // A red/green checker as the variant's colour map.
        let mut checker = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4 {
            for x in 0..4 {
                let red = (x / 2 + y / 2) % 2 == 0;
                let pixel = if red {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 255]
                };
                checker.extend_from_slice(&pixel);
            }
        }
        let variant_color = Arc::new(crate::TextureData::new(4, 4, checker).expect("checker map"));
        let floor = |color: Option<Arc<crate::TextureData>>| ScenePart {
            id: RenderId(1),
            path: "Workspace.Variant".to_owned(),
            cframe: CFrame::new(0.0, -0.5, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(40.0, 1.0, 40.0),
            },
            texture: Some(Arc::clone(&part_texture)),
            appearance: crate::Appearance {
                material: crate::Material::SmoothPlastic,
                color: Color3::new(1.0, 1.0, 1.0),
                ..crate::Appearance::default()
            },
            material_maps: Some(crate::MaterialMaps {
                color,
                studs_per_tile: 4.0,
                ..crate::MaterialMaps::default()
            }),
            ..ScenePart::default()
        };
        let render = |renderer: &mut GpuRenderer, part: ScenePart| {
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
                quality: QualityLevel(21),
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, 128, 128)
                .expect("variant render succeeds")
        };
        let override_pixels = render(&mut renderer, floor(Some(Arc::clone(&variant_color))));
        let fallback_pixels = render(&mut renderer, floor(None));
        let captures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/glass");
        std::fs::create_dir_all(&captures).expect("glass capture directory");
        let path = captures.join("variant-override-after.png");
        std::fs::write(
            &path,
            encode_png(&override_pixels, width as u32, height as u32),
        )
        .expect("variant capture written");
        println!("wrote {}", path.display());
        let coloured = |pixels: &[u8]| {
            let mut red = 0;
            let mut green = 0;
            for pixel in pixels.as_chunks::<4>().0 {
                let (red_channel, green_channel) = (i16::from(pixel[0]), i16::from(pixel[1]));
                if red_channel > 120 && red_channel > green_channel + 40 {
                    red += 1;
                }
                if green_channel > 120 && green_channel > red_channel + 40 {
                    green += 1;
                }
            }
            (red, green)
        };
        let (override_red, override_green) = coloured(&override_pixels);
        let (fallback_red, fallback_green) = coloured(&fallback_pixels);
        assert!(
            override_red > 500 && override_green > 500,
            "the variant colour map is not visible: {override_red} red, {override_green} green"
        );
        assert!(
            fallback_red < 50 && fallback_green < 50,
            "the grey part texture must take over without a variant colour map: {fallback_red} red, {fallback_green} green"
        );
        let luminance = |pixels: &[u8], x: usize, y: usize| {
            let index = (y * width + x) * 4;
            0.2126 * f32::from(pixels[index]) / 255.0
                + 0.7152 * f32::from(pixels[index + 1]) / 255.0
                + 0.0722 * f32::from(pixels[index + 2]) / 255.0
        };
        let mut darkest = 1.0_f32;
        let mut brightest = 0.0_f32;
        for y in 4..height - 4 {
            for x in 4..width - 4 {
                let value = luminance(&fallback_pixels, x, y);
                darkest = darkest.min(value);
                brightest = brightest.max(value);
            }
        }
        assert!(
            brightest - darkest > 0.1,
            "the part texture's stripes are missing in the fallback: {darkest}..{brightest}"
        );
        println!(
            "variant override: {override_red} red, {override_green} green; fallback {fallback_red} red, {fallback_green} green, contrast {:.3}",
            brightest - darkest
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes the demo screenshot to the temp directory"]
    fn gpu_screenshots_demo_neon_and_highlight() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored demo screenshot");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 1280_u32;
        let height = 720_u32;
        let (camera, scene) = demo_scene(width, height);
        let input = FrameInput {
            camera: Some(camera),
            scene,
            lighting: Lighting::default(),
            quality: QualityLevel::AUTOMATIC,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("demo render succeeds");
        let outline_pixels = color_bounds(&pixels, width as usize, height as usize, |pixel| {
            pixel[0].abs_diff(255) <= 2 && pixel[1].abs_diff(220) <= 3 && pixel[2].abs_diff(80) <= 4
        });
        assert!(
            outline_pixels.count > 20,
            "the demo highlight outline is missing: {outline_pixels:?}"
        );
        let saturated_neon = (0..width as usize * height as usize)
            .filter(|index| {
                let pixel = &pixels[index * 4..index * 4 + 4];
                // The reference tone curve desaturates an overbright Neon
                // surface towards white; the ring stays clearly blue-dominant
                // against both the sky and the grass.
                pixel[0] > 120 && pixel[2] > 200 && pixel[2] > pixel[0].saturating_add(24)
            })
            .count();
        assert!(
            saturated_neon > 500,
            "the demo Neon ring is not saturated: {saturated_neon} blue pixels"
        );
        let bytes = encode_png(&pixels, width, height);
        let path = std::env::temp_dir().join("rustblox-render-fidelity.png");
        std::fs::write(&path, bytes).expect("screenshot written");
        println!(
            "wrote {} (outline pixels {}, saturated neon pixels {saturated_neon})",
            path.display(),
            outline_pixels.count
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; renders a world GUI canvas quad"]
    fn world_gui_quad_renders_at_its_projected_rect() {
        use rbx_math::{CFrame, Color3, Vector2};

        use crate::gpu::{
            OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayFrame, OverlayRect,
            OverlayRotatedRect, WorldGuiContent, WorldGuiItem, WorldGuiSubmission,
            open_default_device,
        };
        use crate::text::{
            FontFace, FontSizeKey, GlyphAtlas, GlyphCache, GlyphProvider, RasterGlyph, TextError,
        };
        use crate::{Camera, FrameInput, Lighting, QualityLevel, Scene};

        #[derive(Debug)]
        struct EmptyGlyphs;

        impl GlyphProvider for EmptyGlyphs {
            fn advance_char(&self, _character: char, _face: &FontFace, size: FontSizeKey) -> f32 {
                size.to_px() * 0.5
            }

            fn ascent(&self, _face: &FontFace, size: FontSizeKey) -> f32 {
                size.to_px() * 0.8
            }

            fn rasterize(
                &self,
                _face: &FontFace,
                _size: FontSizeKey,
                _character: char,
            ) -> Result<Option<RasterGlyph>, TextError> {
                Ok(None)
            }
        }

        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored world GUI test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 200_u32;
        let height = 200_u32;
        let camera = Camera {
            cframe: CFrame::new(0.0, 0.0, 10.0),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene::default(),
            lighting: Lighting::default(),
            quality: QualityLevel::AUTOMATIC,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let atlas = GlyphAtlas::new(64, 64, 1).expect("atlas");
        let mut glyphs = GlyphCache::new(Box::new(EmptyGlyphs), atlas);
        let mut frame = OverlayFrame::new();
        let draw_list = OverlayDrawList {
            commands: vec![
                OverlayCommand::Clip(crate::gpu::OverlayClipCommand(crate::gpu::OverlayClipId(0))),
                OverlayCommand::Rect(OverlayRect {
                    rect: OverlayRotatedRect {
                        center: Vector2::new(50.0, 50.0),
                        half_size: Vector2::new(50.0, 50.0),
                        rotation: 0.0,
                    },
                    color: Color3::new(1.0, 0.0, 0.0),
                    transparency: 0.0,
                    corner: OverlayCornerRadii::default(),
                    z_index: 1,
                }),
            ],
            clips: vec![crate::gpu::OverlayClip { shapes: Vec::new() }],
        };
        frame
            .prepare(&draw_list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepared");
        // At depth 10 with a 90-degree vertical FOV, one stud is one tenth of
        // the half-viewport: +/-5 studs maps to the middle 100x100 pixels.
        let items = vec![WorldGuiItem {
            key: 1,
            canvas_size: [100, 100],
            corners: [
                [-5.0, 5.0, 0.0],
                [5.0, 5.0, 0.0],
                [5.0, -5.0, 0.0],
                [-5.0, -5.0, 0.0],
            ],
            always_on_top: true,
            brightness: 1.0,
            light_influence: 0.0,
            light: [1.0; 3],
            distance: 10.0,
            max_distance: 0.0,
            content: Some(WorldGuiContent { frame: &frame }),
        }];
        let submission = WorldGuiSubmission {
            items,
            glyphs: &glyphs,
        };
        let pixels = renderer
            .render_to_rgba_with_overlay_and_world(
                &snapshot,
                width,
                height,
                None,
                Some(&submission),
            )
            .expect("render succeeds");
        let pixel = |x: u32, y: u32| {
            let index = ((y * width + x) * 4) as usize;
            [pixels[index], pixels[index + 1], pixels[index + 2]]
        };
        let centre = pixel(100, 100);
        println!(
            "centre {centre:?} edge {:?} outside {:?}",
            pixel(60, 60),
            pixel(10, 100)
        );
        assert!(
            centre[0] > 200 && centre[1] < 40 && centre[2] < 40,
            "centre is not red: {centre:?}"
        );
        let inside = pixel(60, 60);
        assert!(inside[0] > 200 && inside[1] < 40 && inside[2] < 40);
        let outside = pixel(10, 100);
        assert!(outside[0] < 200 || outside[1] > 60 || outside[2] > 60);
    }

    #[test]
    #[ignore = "requires a GPU adapter; checks world GUI depth against a part"]
    fn world_gui_depth_test_hides_quads_behind_parts() {
        use rbx_math::{CFrame, Color3, Vector2};

        use crate::gpu::{
            OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayFrame, OverlayRect,
            OverlayRotatedRect, WorldGuiContent, WorldGuiItem, WorldGuiSubmission,
            open_default_device,
        };
        use crate::text::{
            FontFace, FontSizeKey, GlyphAtlas, GlyphCache, GlyphProvider, RasterGlyph, TextError,
        };
        use crate::{
            Appearance, Camera, FrameInput, Geometry, Lighting, PartShape, QualityLevel, RenderId,
            Scene, ScenePart,
        };

        #[derive(Debug)]
        struct EmptyGlyphs;
        impl GlyphProvider for EmptyGlyphs {
            fn advance_char(&self, _character: char, _face: &FontFace, size: FontSizeKey) -> f32 {
                size.to_px() * 0.5
            }
            fn ascent(&self, _face: &FontFace, size: FontSizeKey) -> f32 {
                size.to_px() * 0.8
            }
            fn rasterize(
                &self,
                _face: &FontFace,
                _size: FontSizeKey,
                _character: char,
            ) -> Result<Option<RasterGlyph>, TextError> {
                Ok(None)
            }
        }

        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored world GUI depth test");
            return;
        };
        let width = 200_u32;
        let height = 200_u32;
        let camera = Camera {
            cframe: CFrame::new(0.0, 0.0, 10.0),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Block".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: rbx_math::Vector3::new(4.0, 4.0, 4.0),
            },
            appearance: Appearance::default(),
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![part],
                ..Scene::default()
            },
            lighting: Lighting::default(),
            quality: QualityLevel::AUTOMATIC,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let atlas = GlyphAtlas::new(64, 64, 1).expect("atlas");
        let mut glyphs = GlyphCache::new(Box::new(EmptyGlyphs), atlas);
        let mut frame = OverlayFrame::new();
        let draw_list = OverlayDrawList {
            commands: vec![OverlayCommand::Rect(OverlayRect {
                rect: OverlayRotatedRect {
                    center: Vector2::new(50.0, 50.0),
                    half_size: Vector2::new(50.0, 50.0),
                    rotation: 0.0,
                },
                color: Color3::new(1.0, 0.0, 0.0),
                transparency: 0.0,
                corner: OverlayCornerRadii::default(),
                z_index: 1,
            })],
            clips: Vec::new(),
        };
        frame
            .prepare(&draw_list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepared");
        let mut renderer = GpuRenderer::new(device, queue);
        let render = |renderer: &mut GpuRenderer, z: f32| {
            let items = vec![WorldGuiItem {
                key: 1,
                canvas_size: [100, 100],
                corners: [
                    [-2.0, 2.0, z],
                    [2.0, 2.0, z],
                    [2.0, -2.0, z],
                    [-2.0, -2.0, z],
                ],
                always_on_top: false,
                brightness: 1.0,
                light_influence: 0.0,
                light: [1.0; 3],
                distance: 10.0 - z,
                max_distance: 0.0,
                content: Some(WorldGuiContent { frame: &frame }),
            }];
            let submission = WorldGuiSubmission {
                items,
                glyphs: &glyphs,
            };
            let pixels = renderer
                .render_to_rgba_with_overlay_and_world(
                    &snapshot,
                    width,
                    height,
                    None,
                    Some(&submission),
                )
                .expect("render succeeds");
            let index = ((100 * width + 100) * 4) as usize;
            [pixels[index], pixels[index + 1], pixels[index + 2]]
        };
        let in_front = render(&mut renderer, 3.0);
        assert!(
            in_front[0] > 200 && in_front[1] < 50,
            "front quad was not drawn: {in_front:?}"
        );
        let behind = render(&mut renderer, -3.0);
        assert!(
            !(behind[0] > 200 && behind[1] < 50),
            "quad behind the part was not occluded: {behind:?}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes the reference screenshot to target/"]
    fn gpu_screenshots_render_reference() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored reference screenshot");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 1280_u32;
        let height = 720_u32;
        let (camera, scene) = demo_scene(width, height);
        let input = FrameInput {
            camera: Some(camera),
            scene,
            lighting: Lighting::default(),
            quality: QualityLevel::AUTOMATIC,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("reference render succeeds");
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&directory).expect("target directory");
        let path = directory.join("render-reference-after.png");
        std::fs::write(&path, encode_png(&pixels, width, height)).expect("screenshot written");
        println!("wrote {}", path.display());
    }

    /// The `/tmp/demo.rbxlx` world: a grass base, eight Neon blocks in a ring
    /// and a highlight, rendered from the demo camera.
    fn demo_scene(width: u32, height: u32) -> (Camera, Scene) {
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 40.0, 85.0), Vector3::new(0.0, 2.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let mut parts = vec![ScenePart {
            id: RenderId(1),
            path: "Workspace.Base".to_owned(),
            cframe: CFrame::new(0.0, -1.0, 0.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(160.0, 2.0, 160.0),
            },
            appearance: crate::Appearance {
                color: Color3::from_rgb(40.0, 90.0, 60.0),
                material: crate::Material::Grass,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        }];
        for index in 0..8_u64 {
            let angle = index as f32 * std::f32::consts::PI / 4.0;
            parts.push(ScenePart {
                id: RenderId(index + 2),
                path: format!("Workspace.Block{index}"),
                cframe: CFrame::new(
                    angle.cos() * 22.0,
                    4.0 + (index % 2) as f32,
                    angle.sin() * 22.0,
                ),
                geometry: Geometry::Primitive {
                    shape: PartShape::Block,
                    size: Vector3::new(5.0, 5.0, 5.0),
                },
                appearance: crate::Appearance {
                    color: Color3::from_rgb(
                        40.0 + index as f32 * 25.0,
                        120.0 + index as f32 * 8.0,
                        255.0 - index as f32 * 20.0,
                    ),
                    material: crate::Material::Neon,
                    ..crate::Appearance::default()
                },
                ..ScenePart::default()
            });
        }
        let scene = Scene {
            parts,
            highlights: vec![crate::Highlight {
                id: RenderId(9),
                fill_color: Color3::from_rgb(255.0, 60.0, 60.0),
                fill_transparency: 0.2,
                outline_color: Color3::from_rgb(255.0, 220.0, 80.0),
                outline_transparency: 0.0,
                ..crate::Highlight::default()
            }],
            highlight_targets: vec![crate::HighlightTargets {
                highlight: RenderId(9),
                targets: vec![RenderId(2)],
            }],
            ..Scene::default()
        };
        (camera, scene)
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn a_texture_child_draws_over_the_material_atlas() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored decal test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 64_u32;
        let height = 64_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 0.0, 8.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let texture = Arc::new(
            crate::TextureData::new(8, 8, [255, 0, 0, 255].repeat(64)).expect("decal texture"),
        );
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Brick".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(6.0, 6.0, 1.0),
            },
            appearance: crate::Appearance {
                color: Color3::from_rgb(168.0, 96.0, 63.0),
                material: crate::Material::Brick,
                ..crate::Appearance::default()
            },
            decals: vec![crate::DecalPlacement {
                face: rbx_math::NormalId::Back,
                placement: crate::OverlayPlacement::Texture(crate::TextureUv {
                    studs_per_tile: Vector2::new(6.0, 6.0),
                    ..crate::TextureUv::default()
                }),
                texture: Some(texture),
                z_index: 1,
                ..crate::DecalPlacement::default()
            }],
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![part],
                materials: Some(Arc::new(crate::MaterialTextures::procedural())),
                ..Scene::default()
            },
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("decal render succeeds");
        let center = pixel_rgba(&pixels, width as usize, 32, 32);
        assert!(
            center[0] > 150 && center[1] < 60 && center[2] < 60,
            "the Texture child did not draw over the material: {center:?}"
        );
    }

    fn sky_face(r: u8, g: u8, b: u8) -> Arc<crate::TextureData> {
        Arc::new(
            crate::TextureData::new(4, 4, [r, g, b, 255].repeat(16)).expect("sky face texture"),
        )
    }

    fn solid_sky() -> crate::Sky {
        crate::Sky {
            faces: [
                Some(sky_face(255, 0, 0)),     // +X
                Some(sky_face(0, 255, 0)),     // -X
                Some(sky_face(0, 0, 255)),     // +Y
                Some(sky_face(255, 255, 255)), // -Y
                Some(sky_face(255, 255, 0)),   // +Z
                Some(sky_face(255, 0, 255)),   // -Z
            ],
            ..crate::Sky::new()
        }
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn sky_cubemap_samples_the_face_for_the_view_direction() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored sky cubemap test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 32_u32;
        let height = 32_u32;
        let render = |renderer: &mut GpuRenderer, direction: Vector3, orientation: Vector3| {
            let camera = Camera {
                cframe: CFrame::look_at(Vector3::ZERO, direction),
                ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
            };
            let scene = Scene {
                sky: Some(crate::Sky {
                    orientation,
                    ..solid_sky()
                }),
                ..Scene::default()
            };
            let input = FrameInput {
                camera: Some(camera),
                scene,
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, width, height)
                .expect("sky render succeeds")
        };
        let center = |pixels: &[u8]| pixel_rgba(pixels, width as usize, 16, 16);
        let back = center(&render(
            &mut renderer,
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::ZERO,
        ));
        assert!(
            back[0] > 200 && back[1] > 200 && back[2] < 40,
            "back face {back:?}"
        );
        let front = center(&render(
            &mut renderer,
            Vector3::new(0.0, 0.0, -1.0),
            Vector3::ZERO,
        ));
        assert!(
            front[0] > 200 && front[1] < 60 && front[2] > 200,
            "front face {front:?}"
        );
        // A 180-degree SkyboxOrientation samples the opposite face.
        let rotated = center(&render(
            &mut renderer,
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(0.0, 180.0, 0.0),
        ));
        assert!(
            rotated[0] > 200 && rotated[1] < 60 && rotated[2] > 200,
            "rotated face {rotated:?}"
        );
    }

    /// One grass test world: a 24×24 stud terrain quad of `material` at y=0.
    fn grass_quad(material: crate::Material) -> TerrainDraw {
        let corners = [(-12.0, -12.0), (-12.0, 12.0), (12.0, 12.0), (12.0, -12.0)];
        let green = Color3::new(0.42, 0.5, 0.25);
        let vertices = corners
            .map(|(x, z)| TerrainVertex {
                position: Vector3::new(x, 0.0, z),
                normal: Vector3::Y_AXIS,
                color: green,
                material,
            })
            .to_vec();
        TerrainDraw {
            key: 1,
            mesh: Arc::new(TerrainMeshData {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            water: false,
            opacity: 1.0,
            bounds: Bounds::new(
                Vector3::new(-12.0, 0.0, -12.0),
                Vector3::new(12.0, 0.0, 12.0),
            ),
        }
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/grass/"]
    fn grass_blades_sway_with_time_and_stay_off_other_materials() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored grass test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 640_u32;
        let height = 360_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 2.2, 9.0), Vector3::new(0.0, 0.6, 0.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let mut render = |material: crate::Material, enabled: bool, frame_delta: f32| {
            let input = FrameInput {
                camera: Some(camera),
                frame_delta,
                scene: Scene {
                    terrain: vec![grass_quad(material)],
                    sky: Some(crate::Sky {
                        faces: std::array::from_fn(|_| Some(sky_face(120, 175, 235))),
                        ..crate::Sky::new()
                    }),
                    materials: Some(Arc::new(crate::MaterialTextures::procedural())),
                    ..Scene::default()
                },
                lighting: Lighting {
                    technology: Technology::ShadowMap,
                    ..Lighting::default()
                },
                decoration: crate::TerrainDecoration {
                    enabled,
                    grass_length: 0.9,
                    wind: Vector3::new(2.0, 0.0, 0.5),
                },
                quality: QualityLevel(21),
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, width, height)
                .expect("grass render succeeds")
        };
        let first = render(crate::Material::Grass, true, 0.0);
        let second = render(crate::Material::Grass, true, 0.6);
        let plain_first = render(crate::Material::Brick, true, 0.0);
        let plain_second = render(crate::Material::Brick, true, 0.6);
        let without = render(crate::Material::Grass, false, 0.0);

        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/grass");
        std::fs::create_dir_all(&directory).expect("grass directory");
        for (name, pixels) in [
            ("blades-a.png", &first),
            ("blades-b.png", &second),
            ("blades-off.png", &without),
        ] {
            std::fs::write(directory.join(name), encode_png(pixels, width, height))
                .expect("grass screenshot written");
        }

        let mut moved = 0usize;
        let mut visible = 0usize;
        for (a, b) in first
            .as_chunks::<4>()
            .0
            .iter()
            .zip(second.as_chunks::<4>().0.iter())
        {
            if a[0].abs_diff(b[0]) as u32 + a[1].abs_diff(b[1]) as u32 + a[2].abs_diff(b[2]) as u32
                > 12
            {
                moved += 1;
            }
        }
        for (with, without) in first
            .as_chunks::<4>()
            .0
            .iter()
            .zip(without.as_chunks::<4>().0.iter())
        {
            if with[0].abs_diff(without[0]) as u32
                + with[1].abs_diff(without[1]) as u32
                + with[2].abs_diff(without[2]) as u32
                > 12
            {
                visible += 1;
            }
        }
        assert!(
            visible > 2_000,
            "the blades are not visible on the grass terrain: {visible} pixels"
        );
        assert!(
            moved > 1_500,
            "the blades did not move between two frames: {moved} pixels"
        );
        for (a, b) in plain_first
            .as_chunks::<4>()
            .0
            .iter()
            .zip(plain_second.as_chunks::<4>().0.iter())
        {
            assert_eq!(a, b, "non-grass terrain changed between frames");
        }
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn terrain_side_map_colours_a_slope() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored terrain-detail test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 96_u32;
        let height = 96_u32;
        // A 45-degree grass slope facing the camera.
        // Rising away from the camera, so its normal faces up and towards +Z.
        let vertices = [
            (-8.0, 0.0, 8.0),
            (8.0, 8.0, -8.0),
            (-8.0, 8.0, -8.0),
            (8.0, 0.0, 8.0),
        ]
        .map(|(x, y, z)| TerrainVertex {
            position: Vector3::new(x, y, z),
            normal: Vector3::new(0.0, 0.8944272, 0.4472136),
            color: Color3::new(0.42, 0.5, 0.25),
            material: crate::Material::Grass,
        })
        .to_vec();
        let terrain = TerrainDraw {
            key: 1,
            mesh: Arc::new(TerrainMeshData {
                vertices,
                indices: vec![0, 1, 2, 0, 3, 1],
            }),
            water: false,
            opacity: 1.0,
            bounds: Bounds::new(Vector3::new(-8.0, 0.0, -8.0), Vector3::new(8.0, 8.0, 8.0)),
        };
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 12.0, 26.0), Vector3::new(0.0, 4.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let mut render = |materials: Arc<crate::MaterialTextures>| {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    terrain: vec![terrain.clone()],
                    materials: Some(materials),
                    sky: Some(crate::Sky {
                        faces: std::array::from_fn(|_| Some(sky_face(120, 175, 235))),
                        ..crate::Sky::new()
                    }),
                    ..Scene::default()
                },
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, width, height)
                .expect("terrain detail render succeeds")
        };
        // Keep both sets alive: the renderer caches the material arrays by the
        // set's identity, so a dropped-and-reallocated set could be mistaken
        // for the previous one.
        let plain_materials = Arc::new(crate::MaterialTextures::procedural());
        let mut textures = crate::MaterialTextures::procedural();
        let red = crate::TextureData::new(8, 8, [255, 40, 20, 255].repeat(64)).expect("side map");
        textures.set_terrain_tile(crate::Material::Grass, crate::TerrainAxis::Side, &red);
        let mapped_materials = Arc::new(textures);
        assert!(
            mapped_materials
                .terrain()
                .map(crate::TerrainAxis::Side)
                .is_some(),
            "the test did not install a side map"
        );
        let plain = render(Arc::clone(&plain_materials));
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/headless/terrain-detail");
        std::fs::create_dir_all(&directory).expect("detail directory");
        std::fs::write(
            directory.join("plain.png"),
            encode_png(&plain, width, height),
        )
        .expect("plain capture");
        let mapped = render(Arc::clone(&mapped_materials));
        std::fs::write(
            directory.join("side.png"),
            encode_png(&mapped, width, height),
        )
        .expect("side capture");
        let differing = plain
            .as_chunks::<4>()
            .0
            .iter()
            .zip(mapped.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        eprintln!("terrain detail differing pixels: {differing}");
        let centre = |pixels: &[u8]| pixel_rgba(pixels, width as usize, 48, 56);
        let plain_pixel = centre(&plain);
        let mapped_pixel = centre(&mapped);
        assert!(
            differing > 500,
            "the side map did not reach the terrain shader: {differing} pixels"
        );
        assert!(
            mapped_pixel[0] > plain_pixel[0] + 5,
            "the side map did not redden the slope: {plain_pixel:?} vs {mapped_pixel:?}"
        );
        assert!(
            mapped_pixel[1] + 5 < plain_pixel[1],
            "the side map did not displace the top map: {plain_pixel:?} vs {mapped_pixel:?}"
        );
    }

    const SKY_CAPTURE_SIZE: u32 = 128;

    fn white_sky() -> crate::Sky {
        crate::Sky {
            faces: [
                Some(sky_face(255, 255, 255)),
                Some(sky_face(255, 255, 255)),
                Some(sky_face(255, 255, 255)),
                Some(sky_face(255, 255, 255)),
                Some(sky_face(255, 255, 255)),
                Some(sky_face(255, 255, 255)),
            ],
            celestial_bodies_shown: false,
            ..crate::Sky::new()
        }
    }

    fn procedural_sky(star_count: u32, clock_time: f32) -> (Option<crate::Sky>, Lighting) {
        (
            Some(crate::Sky {
                faces: Default::default(),
                star_count,
                sun_angular_size: 0.0,
                moon_angular_size: 0.0,
                ..crate::Sky::new()
            }),
            Lighting {
                clock_time,
                ..Lighting::default()
            },
        )
    }

    fn render_sky_frame(
        renderer: &mut GpuRenderer,
        sky: Option<crate::Sky>,
        lighting: Lighting,
        direction: Vector3,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::ZERO, direction),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                sky,
                ..Scene::default()
            },
            lighting,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("sky render succeeds")
    }

    fn sky_capture_directory() -> std::path::PathBuf {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/sky");
        std::fs::create_dir_all(&directory).expect("sky capture directory");
        directory
    }

    fn save_sky_capture(name: &str, pixels: &[u8], width: u32, height: u32) {
        let path = sky_capture_directory().join(name);
        std::fs::write(&path, encode_png(pixels, width, height)).expect("sky capture written");
        println!("wrote {}", path.display());
    }

    fn expected_display_byte(radiance: f32) -> i32 {
        (crate::tonemap_channel(radiance, 0.0, crate::TonemapperPreset::Default) * 255.0).round()
            as i32
    }

    #[test]
    #[ignore = "requires a GPU adapter; prints the star field cost at 1280x720"]
    fn gpu_sky_star_field_cost() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored star cost test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 1280_u32;
        let height = 720_u32;
        let direction = Vector3::new(0.6, 0.6, 0.53);
        let mut averages = [0.0_f64; 2];
        for (index, star_count) in [0_u32, 3000].into_iter().enumerate() {
            // Warm up the pipeline before timing.
            for _ in 0..10 {
                let (sky, lighting) = procedural_sky(star_count, 0.0);
                let _ = render_sky_frame(&mut renderer, sky, lighting, direction, width, height);
            }
            let start = std::time::Instant::now();
            let frames = 60;
            for _ in 0..frames {
                let (sky, lighting) = procedural_sky(star_count, 0.0);
                let _ = render_sky_frame(&mut renderer, sky, lighting, direction, width, height);
            }
            averages[index] = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
        }
        println!(
            "sky star field at {width}x{height}: StarCount 0 {:.2} ms, StarCount 3000 {:.2} ms, delta {:.2} ms",
            averages[0],
            averages[1],
            averages[1] - averages[0],
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/sky/*.png"]
    fn gpu_sky_tint_stars_and_celestial_capture() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored sky capture test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);

        // 0. The default procedural sky with no Sky instance.
        let default_pixels = render_sky_frame(
            &mut renderer,
            None,
            Lighting::default(),
            Vector3::new(0.0, 0.15, 1.0),
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        save_sky_capture(
            "default.png",
            &default_pixels,
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        let horizon = pixel_rgba(
            &default_pixels,
            SKY_CAPTURE_SIZE as usize,
            SKY_CAPTURE_SIZE as usize / 2,
            SKY_CAPTURE_SIZE as usize / 2,
        );
        assert!(
            horizon[2] > horizon[0],
            "the default sky is not blue at the horizon: {horizon:?}"
        );

        // 1. The tint gradient on a white cubemap at three elevations. The
        // reference tints in gamma space and squares in the fragment shader,
        // so a white face produces `tint^2` in linear space; the display
        // curve then maps it to the captured byte.
        let tint = crate::sky_tint(5.5, 1.0);
        let directions = [
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(0.0, 0.5, 0.866_025_4),
            Vector3::new(0.0, 1.0, 0.0),
        ];
        let names = ["tint-horizon.png", "tint-mid.png", "tint-zenith.png"];
        for (index, direction) in directions.iter().enumerate() {
            let pixels = render_sky_frame(
                &mut renderer,
                Some(white_sky()),
                Lighting {
                    clock_time: 5.5,
                    ..Lighting::default()
                },
                *direction,
                SKY_CAPTURE_SIZE,
                SKY_CAPTURE_SIZE,
            );
            save_sky_capture(names[index], &pixels, SKY_CAPTURE_SIZE, SKY_CAPTURE_SIZE);
            let colour = pixel_rgba(
                &pixels,
                SKY_CAPTURE_SIZE as usize,
                SKY_CAPTURE_SIZE as usize / 2,
                SKY_CAPTURE_SIZE as usize / 2,
            );
            let elevation = direction.y / direction.magnitude();
            let expected = crate::tint_at(tint.top, tint.bottom, elevation);
            for (channel, actual) in colour[..3].iter().enumerate() {
                let linear = match channel {
                    0 => expected.r,
                    1 => expected.g,
                    _ => expected.b,
                };
                let wanted = expected_display_byte(linear * linear);
                assert!(
                    (i32::from(*actual) - wanted).abs() <= 2,
                    "elevation {elevation}: channel {channel} is {actual}, want {wanted}"
                );
            }
        }

        // 2. StarCount 0 versus 3000 at night. The procedural sky is a dark
        // gradient at midnight, so only the star sprites exceed the
        // brightness threshold.
        let star_direction = Vector3::new(0.6, 0.6, 0.53);
        let mut star_counts = [0_usize; 2];
        for (index, star_count) in [0_u32, 3000].into_iter().enumerate() {
            let (sky, lighting) = procedural_sky(star_count, 0.0);
            let pixels = render_sky_frame(
                &mut renderer,
                sky,
                lighting,
                star_direction,
                SKY_CAPTURE_SIZE,
                SKY_CAPTURE_SIZE,
            );
            let name = format!("night-star-{star_count}.png");
            save_sky_capture(&name, &pixels, SKY_CAPTURE_SIZE, SKY_CAPTURE_SIZE);
            star_counts[index] = (0..SKY_CAPTURE_SIZE as usize)
                .flat_map(|y| (0..SKY_CAPTURE_SIZE as usize).map(move |x| (x, y)))
                .filter(|(x, y)| pixel_luminance(&pixels, SKY_CAPTURE_SIZE as usize, *x, *y) > 0.5)
                .count();
        }
        assert_eq!(star_counts[0], 0, "StarCount 0 still drew stars");
        assert!(
            star_counts[1] > 20,
            "StarCount 3000 drew too few stars: {}",
            star_counts[1]
        );

        // 3. Sun and moon sprites from the supplied textures. The sun texture
        // is red on its left half and blue on its right, so the capture also
        // checks the camera-aligned billboard orientation.
        let sun_texture = Arc::new(
            crate::TextureData::new(
                4,
                4,
                (0..4)
                    .flat_map(|_| {
                        [255_u8, 0, 0, 255]
                            .into_iter()
                            .chain([255, 0, 0, 255])
                            .chain([0_u8, 0, 255, 255])
                            .chain([0_u8, 0, 255, 255])
                    })
                    .collect(),
            )
            .expect("sun texture"),
        );
        let moon_texture = Arc::new(
            crate::TextureData::new(4, 4, [200, 200, 200, 255].repeat(16)).expect("moon texture"),
        );
        let sun_lighting = Lighting {
            clock_time: 7.0,
            ..Lighting::default()
        };
        let sun_direction = sun_lighting.celestial().sun_direction;
        let sun_sky = crate::Sky {
            faces: Default::default(),
            sun: Some(sun_texture),
            moon: None,
            moon_angular_size: 0.0,
            ..crate::Sky::new()
        };
        let sun_pixels = render_sky_frame(
            &mut renderer,
            Some(sun_sky.clone()),
            sun_lighting,
            sun_direction,
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        save_sky_capture("sun.png", &sun_pixels, SKY_CAPTURE_SIZE, SKY_CAPTURE_SIZE);
        let centre = SKY_CAPTURE_SIZE as usize / 2;
        let left = pixel_rgba(&sun_pixels, SKY_CAPTURE_SIZE as usize, centre - 8, centre);
        let right = pixel_rgba(&sun_pixels, SKY_CAPTURE_SIZE as usize, centre + 8, centre);
        assert!(
            left[0] > left[2] && right[2] > right[0],
            "the sun billboard is not camera-aligned: left {left:?}, right {right:?}"
        );
        // A frame with the sprite sized to zero isolates the disc: the sky's
        // sun glow is unchanged, so only the sprite pixels differ.
        let no_sprite_sky = crate::Sky {
            sun_angular_size: 0.0,
            ..sun_sky.clone()
        };
        let no_sprite_pixels = render_sky_frame(
            &mut renderer,
            Some(no_sprite_sky),
            sun_lighting,
            sun_direction,
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        let no_left = pixel_rgba(
            &no_sprite_pixels,
            SKY_CAPTURE_SIZE as usize,
            centre - 8,
            centre,
        );
        let no_right = pixel_rgba(
            &no_sprite_pixels,
            SKY_CAPTURE_SIZE as usize,
            centre + 8,
            centre,
        );
        assert!(
            i32::from(left[0]) - i32::from(no_left[0]) > 20,
            "the sun sprite is missing its red half: {left:?} vs {no_left:?}"
        );
        assert!(
            i32::from(right[2]) - i32::from(no_right[2]) > 10,
            "the sun sprite is missing its blue half: {right:?} vs {no_right:?}"
        );
        let sprite_corner = pixel_luminance(&sun_pixels, SKY_CAPTURE_SIZE as usize, 8, 8)
            - pixel_luminance(&no_sprite_pixels, SKY_CAPTURE_SIZE as usize, 8, 8);
        assert!(
            sprite_corner.abs() < 0.01,
            "the sun sprite covers the whole frame: corner difference {sprite_corner}"
        );

        // The same disc without a loaded SunTextureId is the procedural
        // fallback and must remain visible.
        let fallback_sky = crate::Sky {
            sun: None,
            ..sun_sky.clone()
        };
        let fallback_pixels = render_sky_frame(
            &mut renderer,
            Some(fallback_sky),
            sun_lighting,
            sun_direction,
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        save_sky_capture(
            "sun-fallback.png",
            &fallback_pixels,
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        assert!(
            pixel_luminance(&fallback_pixels, SKY_CAPTURE_SIZE as usize, centre, centre) > 0.5,
            "the procedural sun fallback is missing"
        );

        // The moon is opposite the sun. At midnight it is overhead.
        let moon_lighting = Lighting {
            clock_time: 0.0,
            ..Lighting::default()
        };
        let moon_direction = moon_lighting.celestial().moon_direction;
        let moon_sky = crate::Sky {
            faces: Default::default(),
            sun: None,
            moon: Some(moon_texture),
            sun_angular_size: 0.0,
            ..crate::Sky::new()
        };
        let moon_pixels = render_sky_frame(
            &mut renderer,
            Some(moon_sky),
            moon_lighting,
            moon_direction,
            SKY_CAPTURE_SIZE,
            SKY_CAPTURE_SIZE,
        );
        save_sky_capture("moon.png", &moon_pixels, SKY_CAPTURE_SIZE, SKY_CAPTURE_SIZE);
        assert!(
            pixel_luminance(&moon_pixels, SKY_CAPTURE_SIZE as usize, centre, centre) > 0.3,
            "the moon sprite is missing"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/clouds/*.png"]
    fn gpu_screenshots_clouds() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the cloud screenshot");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 1280_u32;
        let height = 720_u32;
        let camera = Camera {
            cframe: CFrame::look_at(
                Vector3::new(0.0, 30.0, 40.0),
                Vector3::new(0.0, 420.0, -1200.0),
            ),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let sky = || crate::Sky {
            faces: std::array::from_fn(|_| Some(sky_face(135, 180, 235))),
            celestial_bodies_shown: false,
            ..crate::Sky::new()
        };
        let render = |renderer: &mut GpuRenderer,
                      clouds: Option<crate::Clouds>,
                      parts: Vec<ScenePart>|
         -> Vec<u8> {
            let input = FrameInput {
                camera: Some(camera),
                scene: Scene {
                    parts,
                    sky: Some(sky()),
                    clouds,
                    ..Scene::default()
                },
                ..FrameInput::default()
            };
            let snapshot = input.build().expect("camera present");
            renderer
                .render_to_rgba(&snapshot, width, height)
                .expect("cloud render succeeds")
        };
        let clear = render(&mut renderer, None, Vec::new());
        let default_clouds = render(&mut renderer, Some(crate::Clouds::default()), Vec::new());
        let high = render(
            &mut renderer,
            Some(crate::Clouds {
                cover: 1.0,
                density: 1.0,
                ..crate::Clouds::default()
            }),
            Vec::new(),
        );
        let disabled = render(
            &mut renderer,
            Some(crate::Clouds {
                enabled: false,
                cover: 1.0,
                density: 1.0,
                ..crate::Clouds::default()
            }),
            Vec::new(),
        );
        assert_eq!(
            disabled, clear,
            "Clouds.Enabled = false must reproduce the cloudless image bit for bit"
        );
        let cover_zero = render(
            &mut renderer,
            Some(crate::Clouds {
                cover: 0.0,
                ..crate::Clouds::default()
            }),
            Vec::new(),
        );
        assert_eq!(
            cover_zero, clear,
            "Clouds.Cover = 0 must leave a clear sky bit for bit"
        );
        let density_zero = render(
            &mut renderer,
            Some(crate::Clouds {
                density: 0.0,
                ..crate::Clouds::default()
            }),
            Vec::new(),
        );
        assert_eq!(
            density_zero, clear,
            "Clouds.Density = 0 must leave a clear sky bit for bit"
        );
        let tinted = render(
            &mut renderer,
            Some(crate::Clouds {
                cover: 1.0,
                density: 1.0,
                color: Color3::new(1.0, 0.25, 0.2),
                ..crate::Clouds::default()
            }),
            Vec::new(),
        );
        let mut red = 0i64;
        let mut blue = 0i64;
        for y in 0..(height as usize / 2) {
            for x in 0..width as usize {
                let index = (y * width as usize + x) * 4;
                red += i64::from(tinted[index]);
                blue += i64::from(tinted[index + 2]);
            }
        }
        assert!(
            red > blue,
            "Clouds.Color must tint the layer (red {red}, blue {blue})"
        );
        let repeated = render(&mut renderer, Some(crate::Clouds::default()), Vec::new());
        assert_eq!(
            default_clouds, repeated,
            "the cloud pass must be deterministic for the same snapshot"
        );

        let wall = ScenePart {
            id: RenderId(3),
            path: "Workspace.CloudWall".to_owned(),
            cframe: CFrame::new(0.0, 150.0, -400.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(500.0, 400.0, 8.0),
            },
            appearance: crate::Appearance {
                color: Color3::new(0.3, 0.3, 0.35),
                material: crate::Material::Slate,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let geometry_clear = render(&mut renderer, None, vec![wall.clone()]);
        let geometry_clouds = render(&mut renderer, Some(crate::Clouds::default()), vec![wall]);
        let mut covered = 0usize;
        let mut cloud_pixels = 0usize;
        for index in (0..clear.len()).step_by(4) {
            let differs = clear[index..index + 3] != geometry_clear[index..index + 3];
            if differs {
                covered += 1;
                assert_eq!(
                    geometry_clear[index..index + 4],
                    geometry_clouds[index..index + 4],
                    "clouds drew over geometry at byte {index}"
                );
            } else if geometry_clear[index..index + 4] != geometry_clouds[index..index + 4] {
                cloud_pixels += 1;
            }
        }
        assert!(covered > 10_000, "the wall covers only {covered} pixels");
        assert!(
            cloud_pixels > 10_000,
            "clouds cover only {cloud_pixels} sky pixels"
        );

        // Count pixels that differ from the clear sky in the upper half. The
        // higher coverage setting must cover at least as much sky.
        let coverage = |pixels: &[u8]| {
            let mut count = 0usize;
            for y in 0..(height as usize / 2) {
                for x in 0..width as usize {
                    let index = (y * width as usize + x) * 4;
                    if pixels[index..index + 3] != clear[index..index + 3] {
                        count += 1;
                    }
                }
            }
            count
        };
        let default_coverage = coverage(&default_clouds);
        let high_coverage = coverage(&high);
        assert!(
            default_coverage > 20_000,
            "the default cloud layer covers only {default_coverage} pixels"
        );
        assert!(
            high_coverage > default_coverage,
            "high cover {high_coverage} does not exceed the default {default_coverage}"
        );
        // The reference discards rays below the cloud shell's horizon. The
        // camera is pitched up, so the last rows look at the lower sky and
        // must stay cloudless.
        for y in (height as usize - 10)..height as usize {
            for x in 0..width as usize {
                let index = (y * width as usize + x) * 4;
                assert_eq!(
                    default_clouds[index..index + 4],
                    clear[index..index + 4],
                    "a ray below the horizon drew a cloud at ({x}, {y})"
                );
            }
        }

        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless/clouds");
        std::fs::create_dir_all(&directory).expect("clouds directory");
        for (name, pixels) in [
            ("clear.png", &clear),
            ("default.png", &default_clouds),
            ("high.png", &high),
            ("disabled.png", &disabled),
            ("geometry-clear.png", &geometry_clear),
            ("geometry-clouds.png", &geometry_clouds),
        ] {
            let path = directory.join(name);
            std::fs::write(&path, encode_png(pixels, width, height)).expect("screenshot written");
            println!("wrote {}", path.display());
        }
    }

    #[test]
    #[ignore = "requires a GPU adapter; prints the cloud pass cost"]
    fn gpu_cloud_pass_cost() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the cloud cost measurement");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 1280_u32;
        let height = 720_u32;
        let camera = Camera {
            cframe: CFrame::look_at(
                Vector3::new(0.0, 30.0, 40.0),
                Vector3::new(0.0, 420.0, -1200.0),
            ),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let sky = crate::Sky {
            faces: std::array::from_fn(|_| Some(sky_face(135, 180, 235))),
            celestial_bodies_shown: false,
            ..crate::Sky::new()
        };
        let snapshot_for = |clouds: Option<crate::Clouds>| {
            FrameInput {
                camera: Some(camera),
                scene: Scene {
                    sky: Some(sky.clone()),
                    clouds,
                    ..Scene::default()
                },
                ..FrameInput::default()
            }
            .build()
            .expect("camera present")
        };
        let clear = snapshot_for(None);
        let cloudy = snapshot_for(Some(crate::Clouds::default()));
        let frames = 30;
        let time = |renderer: &mut GpuRenderer, snapshot: &crate::RenderSnapshot| {
            let wait = |renderer: &GpuRenderer| {
                renderer
                    .device()
                    .poll(wgpu::PollType::wait_indefinitely())
                    .expect("device poll");
            };
            // Warm the pipelines and the target set first.
            renderer
                .render_to_offscreen_with_overlay(snapshot, width, height, None)
                .expect("warm-up render");
            wait(renderer);
            let start = std::time::Instant::now();
            for _ in 0..frames {
                renderer
                    .render_to_offscreen_with_overlay(snapshot, width, height, None)
                    .expect("timed render");
            }
            // The offscreen call submits and returns; waiting here makes the
            // loop measure the GPU frame, not just command encoding.
            wait(renderer);
            start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames)
        };
        let clear_ms = time(&mut renderer, &clear);
        let cloudy_ms = time(&mut renderer, &cloudy);
        println!(
            "1280x720: clear sky {clear_ms:.3} ms, default Clouds {cloudy_ms:.3} ms, cloud pass {:.3} ms",
            cloudy_ms - clear_ms
        );
        assert!(cloudy_ms > 0.0);
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/materials/terrain-after.png"]
    fn gpu_screenshots_material_terrain_and_water() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ignored material screenshot");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 640_u32;
        let height = 360_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 6.0, 14.0), Vector3::new(0.0, 2.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let grass = Color3::new(0.42, 0.5, 0.25);
        let terrain = |positions: [(f32, f32); 4], water: bool, material: crate::Material| {
            let vertices = positions
                .map(|(x, z)| TerrainVertex {
                    position: Vector3::new(x, 0.0, z),
                    normal: Vector3::Y_AXIS,
                    color: if water {
                        Color3::new(0.05, 0.33, 0.36)
                    } else {
                        grass
                    },
                    material,
                })
                .to_vec();
            let bounds = Bounds::new(
                Vector3::new(-24.0, 0.0, -24.0),
                Vector3::new(24.0, 0.0, 24.0),
            );
            TerrainDraw {
                key: if water { 2 } else { 1 },
                mesh: Arc::new(TerrainMeshData {
                    vertices,
                    indices: vec![0, 1, 2, 0, 2, 3],
                }),
                water,
                opacity: 0.7,
                bounds,
            }
        };
        let ground = terrain(
            [(-24.0, -24.0), (-24.0, 24.0), (24.0, 24.0), (24.0, -24.0)],
            false,
            crate::Material::Grass,
        );
        let water = terrain(
            [(-12.0, 2.0), (-12.0, 14.0), (12.0, 14.0), (12.0, 2.0)],
            true,
            crate::Material::Water,
        );
        let wall = ScenePart {
            id: RenderId(3),
            path: "Workspace.BrickWall".to_owned(),
            cframe: CFrame::new(0.0, 3.0, -6.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(16.0, 6.0, 1.0),
            },
            appearance: crate::Appearance {
                color: Color3::from_rgb(168.0, 96.0, 63.0),
                material: crate::Material::Brick,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        // A transparent part draws in the transparent phase, which binds a
        // scene material group at slot 2 and used to leave the water pipeline
        // with the wrong group; keep one here so the ordering stays covered.
        let bubble = ScenePart {
            id: RenderId(4),
            path: "Workspace.Bubble".to_owned(),
            cframe: CFrame::new(0.0, 2.0, 4.0),
            geometry: Geometry::Primitive {
                shape: PartShape::Ball,
                size: Vector3::new(2.0, 2.0, 2.0),
            },
            appearance: crate::Appearance {
                color: Color3::from_rgb(200.0, 230.0, 255.0),
                material: crate::Material::SmoothPlastic,
                transparency: 0.5,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let scene = Scene {
            parts: vec![wall, bubble],
            terrain: vec![ground, water],
            sky: Some(crate::Sky {
                faces: std::array::from_fn(|_| Some(sky_face(120, 175, 235))),
                ..crate::Sky::new()
            }),
            materials: Some(Arc::new(crate::MaterialTextures::procedural())),
            ..Scene::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        let pixels = renderer
            .render_to_rgba(&snapshot, width, height)
            .expect("material render succeeds");
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/headless/materials");
        std::fs::create_dir_all(&directory).expect("materials directory");
        let path = directory.join("terrain-after.png");
        std::fs::write(&path, encode_png(&pixels, width, height)).expect("screenshot written");
        println!("wrote {}", path.display());

        let grass_pixel = pixel_rgba(&pixels, width as usize, 100, 220);
        assert!(
            grass_pixel[1] > grass_pixel[0] && grass_pixel[1] > grass_pixel[2],
            "terrain grass is not green: {grass_pixel:?}"
        );
        let mut distinct = std::collections::BTreeSet::new();
        for x in 20..180 {
            let pixel = pixel_rgba(&pixels, width as usize, x, 220);
            distinct.insert((pixel[0] / 4, pixel[1] / 4, pixel[2] / 4));
        }
        assert!(
            distinct.len() > 6,
            "the terrain material map has no texture variation: {distinct:?}"
        );
        let mut wall_colours = std::collections::BTreeSet::new();
        for x in 250..390 {
            for y in 100..170 {
                let pixel = pixel_rgba(&pixels, width as usize, x, y);
                wall_colours.insert((pixel[0] / 6, pixel[1] / 6, pixel[2] / 6));
            }
        }
        assert!(
            wall_colours.len() > 8,
            "the brick wall is untextured: {wall_colours:?}"
        );
        let water_pixels = (200..440)
            .flat_map(|x| (250..340).map(move |y| (x, y)))
            .filter(|(x, y)| {
                let pixel = pixel_rgba(&pixels, width as usize, *x, *y);
                pixel[2] > pixel[0].saturating_add(15) && pixel[2] > pixel[1]
            })
            .count();
        assert!(
            water_pixels > 100,
            "the water surface is missing: {water_pixels}"
        );
    }

    fn encode_png(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer.write_image_data(pixels).expect("png data");
            writer.finish().expect("png finish");
        }
        bytes
    }

    fn render_material_block(
        renderer: &mut GpuRenderer,
        camera: Camera,
        material: crate::Material,
        color: Color3,
        lighting: Lighting,
        quality: QualityLevel,
    ) -> Vec<u8> {
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Part".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(6.0, 6.0, 6.0),
            },
            appearance: crate::Appearance {
                material,
                color,
                ..crate::Appearance::default()
            },
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(camera),
            scene: Scene {
                parts: vec![part],
                ..Scene::default()
            },
            lighting,
            quality,
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        renderer
            .render_to_rgba(&snapshot, 64, 64)
            .expect("material render succeeds")
    }

    fn render_highlight_frame(
        renderer: &mut GpuRenderer,
        camera: Camera,
        highlight: Option<(f32, f32, f32)>,
    ) -> Vec<u8> {
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Highlighted".to_owned(),
            cframe: CFrame::IDENTITY,
            geometry: Geometry::Primitive {
                shape: PartShape::Block,
                size: Vector3::new(6.0, 6.0, 6.0),
            },
            ..ScenePart::default()
        };
        let mut scene = Scene {
            parts: vec![part],
            ..Scene::default()
        };
        if let Some((fill_transparency, outline_transparency, line_thickness)) = highlight {
            scene.highlights.push(crate::Highlight {
                id: RenderId(9),
                fill_color: Color3::from_rgb(255.0, 60.0, 60.0),
                fill_transparency,
                outline_color: Color3::from_rgb(255.0, 220.0, 80.0),
                outline_transparency,
                line_thickness,
                ..crate::Highlight::default()
            });
            scene.highlight_targets.push(crate::HighlightTargets {
                highlight: RenderId(9),
                targets: vec![RenderId(1)],
            });
        }
        let input = FrameInput {
            camera: Some(camera),
            scene,
            lighting: Lighting {
                technology: Technology::ShadowMap,
                ..Lighting::default()
            },
            quality: QualityLevel(14),
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        renderer
            .render_to_rgba(&snapshot, 96, 96)
            .expect("highlight render succeeds")
    }

    fn srgb_decode_byte(value: u8) -> f32 {
        let encoded = f32::from(value) / 255.0;
        if encoded <= 0.04045 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        }
    }

    fn mean_linear(pixels: &[u8], width: usize, x: usize, y: usize, size: usize) -> [f32; 3] {
        let mut sum = [0.0_f32; 3];
        let mut count = 0.0_f32;
        for row in y..y + size {
            for column in x..x + size {
                let index = (row * width + column) * 4;
                for channel in 0..3 {
                    sum[channel] += srgb_decode_byte(pixels[index + channel]);
                }
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    }

    fn linear_luminance(color: [f32; 3]) -> f32 {
        0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2]
    }

    fn pixel_rgba(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let index = (y * width + x) * 4;
        [
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        ]
    }

    #[derive(Debug, Clone, Copy)]
    struct ColorBounds {
        min_x: usize,
        min_y: usize,
        max_x: usize,
        max_y: usize,
        count: usize,
    }

    impl ColorBounds {
        fn empty() -> Self {
            Self {
                min_x: usize::MAX,
                min_y: usize::MAX,
                max_x: 0,
                max_y: 0,
                count: 0,
            }
        }

        fn is_empty(self) -> bool {
            self.count == 0
        }
    }

    fn color_bounds(
        pixels: &[u8],
        width: usize,
        height: usize,
        matches: impl Fn([u8; 4]) -> bool,
    ) -> ColorBounds {
        let mut bounds = ColorBounds::empty();
        for y in 0..height {
            for x in 0..width {
                if matches(pixel_rgba(pixels, width, x, y)) {
                    bounds.min_x = bounds.min_x.min(x);
                    bounds.min_y = bounds.min_y.min(y);
                    bounds.max_x = bounds.max_x.max(x);
                    bounds.max_y = bounds.max_y.max(y);
                    bounds.count += 1;
                }
            }
        }
        bounds
    }

    fn light_grid_room(width: f32, depth: f32, height: f32, window: bool) -> Vec<ScenePart> {
        let mut parts = Vec::new();
        let mut id = 1_u64;
        let mut part = |position: Vector3, size: Vector3| {
            parts.push(ScenePart {
                id: RenderId(id),
                path: format!("Workspace.Room{id}"),
                cframe: CFrame::from_position(position),
                geometry: Geometry::Primitive {
                    shape: PartShape::Block,
                    size,
                },
                appearance: crate::Appearance {
                    color: Color3::new(1.0, 1.0, 1.0),
                    material: crate::Material::SmoothPlastic,
                    ..crate::Appearance::default()
                },
                ..ScenePart::default()
            });
            id += 1;
        };
        part(
            Vector3::new(0.0, -1.0, 0.0),
            Vector3::new(width, 2.0, depth),
        );
        part(
            Vector3::new(0.0, height + 1.0, 0.0),
            Vector3::new(width, 2.0, depth),
        );
        part(
            Vector3::new(-width * 0.5 - 1.0, height * 0.5, 0.0),
            Vector3::new(2.0, height + 2.0, depth + 4.0),
        );
        part(
            Vector3::new(width * 0.5 + 1.0, height * 0.5, 0.0),
            Vector3::new(2.0, height + 2.0, depth + 4.0),
        );
        part(
            Vector3::new(0.0, height * 0.5, -depth * 0.5 - 1.0),
            Vector3::new(width + 4.0, height + 2.0, 2.0),
        );
        let front = depth * 0.5 + 1.0;
        if !window {
            part(
                Vector3::new(0.0, height * 0.5, front),
                Vector3::new(width + 4.0, height + 2.0, 2.0),
            );
        } else {
            // A window opening between x = -6..6 and y = -2..4.
            part(
                Vector3::new(0.0, height * 0.5 - 8.0, front),
                Vector3::new(width + 4.0, height - 12.0, 2.0),
            );
            part(
                Vector3::new(0.0, height * 0.5 + 8.0, front),
                Vector3::new(width + 4.0, height - 12.0, 2.0),
            );
            part(
                Vector3::new(-(width * 0.25 + 3.0), 1.0, front),
                Vector3::new(width * 0.5 - 6.0, 12.0, 2.0),
            );
            part(
                Vector3::new(width * 0.25 + 3.0, 1.0, front),
                Vector3::new(width * 0.5 - 6.0, 12.0, 2.0),
            );
        }
        parts
    }

    fn black_room_lighting() -> Lighting {
        Lighting {
            ambient: Color3::new(0.0, 0.0, 0.0),
            outdoor_ambient: Color3::new(0.0, 0.0, 0.0),
            brightness: 0.0,
            global_shadows: false,
            environment_diffuse_scale: 0.0,
            environment_specular_scale: 0.0,
            technology: Technology::Future,
            ..Lighting::default()
        }
    }

    fn patch_mean(pixels: &[u8], width: u32, x: u32, y: u32, half: u32) -> [f32; 3] {
        let mut sum = [0.0_f32; 3];
        let mut count = 0.0_f32;
        for py in y.saturating_sub(half)..y + half {
            for px in x.saturating_sub(half)..x + half {
                let index = ((py * width + px) * 4) as usize;
                for channel in 0..3 {
                    sum[channel] += pixels[index + channel] as f32;
                }
                count += 1.0;
            }
        }
        [
            sum[0] / count.max(1.0),
            sum[1] / count.max(1.0),
            sum[2] / count.max(1.0),
        ]
    }

    fn write_light_grid_capture(name: &str, pixels: &[u8], width: u32, height: u32) {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/headless/lightgrid");
        std::fs::create_dir_all(&directory).expect("capture directory");
        let path = directory.join(name);
        std::fs::write(&path, encode_png(pixels, width, height)).expect("capture written");
        println!("wrote {}", path.display());
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/lightgrid/coloured-room.png"]
    fn light_grid_bleeds_a_coloured_light_onto_ceiling() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the light-grid capture");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 320_u32;
        let height = 180_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 5.0, 10.0), Vector3::new(0.0, 9.0, 0.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        // The light sits above the ceiling, so no direct N·L term reaches the
        // ceiling's underside: every red pixel there comes from the grid fill.
        let light = crate::LocalLight {
            id: RenderId(100),
            kind: crate::LocalLightKind::Point,
            cframe: CFrame::from_position(Vector3::new(0.0, 16.0, 0.0)),
            color: Color3::new(1.0, 0.05, 0.02),
            brightness: 8.0,
            range: 30.0,
            ..crate::LocalLight::default()
        };
        let scene = Scene {
            parts: light_grid_room(40.0, 32.0, 12.0, false),
            lights: vec![light],
            ..Scene::default()
        };
        let base = FrameInput {
            camera: Some(camera),
            scene,
            lighting: black_room_lighting(),
            quality: QualityLevel(21),
            ..FrameInput::default()
        };
        let off = base.build().expect("camera present");
        let off_pixels = renderer
            .render_to_rgba(&off, width, height)
            .expect("grid-off render");
        let on = FrameInput {
            light_grid: crate::LightGridSettings {
                enabled: true,
                local_light_bounce: 1.0,
                ..crate::LightGridSettings::default()
            },
            ..base
        }
        .build()
        .expect("camera present");
        let on_pixels = renderer
            .render_to_rgba(&on, width, height)
            .expect("grid-on render");
        let ceiling_off = patch_mean(&off_pixels, width, width / 2, height / 3, 6);
        let ceiling_on = patch_mean(&on_pixels, width, width / 2, height / 3, 6);
        write_light_grid_capture("coloured-room.png", &on_pixels, width, height);
        assert!(
            ceiling_on[0] > ceiling_off[0] + 4.0,
            "the grid must add red fill to the ceiling: off {ceiling_off:?} on {ceiling_on:?}"
        );
        assert!(
            ceiling_on[0] > ceiling_on[1] + 10.0 && ceiling_on[0] > ceiling_on[2] + 10.0,
            "the fill must carry the light's colour: {ceiling_on:?}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/lightgrid/window-wall.png"]
    fn light_grid_makes_the_window_wall_brighter() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the skylight capture");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 320_u32;
        let height = 180_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 2.0, 0.0), Vector3::new(0.0, 2.0, 24.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let lighting = Lighting {
            ambient: Color3::new(0.0, 0.0, 0.0),
            outdoor_ambient: Color3::new(1.0, 1.0, 1.0),
            brightness: 0.0,
            global_shadows: true,
            environment_diffuse_scale: 0.0,
            environment_specular_scale: 0.0,
            technology: Technology::Future,
            ..Lighting::default()
        };
        let scene = Scene {
            parts: light_grid_room(64.0, 48.0, 16.0, true),
            ..Scene::default()
        };
        let base = FrameInput {
            camera: Some(camera),
            scene,
            lighting,
            quality: QualityLevel(21),
            ..FrameInput::default()
        };
        let on = FrameInput {
            light_grid: crate::LightGridSettings {
                enabled: true,
                ..crate::LightGridSettings::default()
            },
            ..base.clone()
        }
        .build()
        .expect("camera present");
        let on_pixels = renderer
            .render_to_rgba(&on, width, height)
            .expect("grid-on render");
        let off = FrameInput {
            light_grid: crate::LightGridSettings::default(),
            ..base
        }
        .build()
        .expect("camera present");
        let off_pixels = renderer
            .render_to_rgba(&off, width, height)
            .expect("grid-off render");
        let near = patch_mean(
            &on_pixels,
            width,
            (width as f32 * 0.38) as u32,
            (height as f32 * 0.70) as u32,
            4,
        );
        let far = patch_mean(
            &on_pixels,
            width,
            (width as f32 * 0.08) as u32,
            (height as f32 * 0.70) as u32,
            4,
        );
        let near_flat = patch_mean(
            &off_pixels,
            width,
            (width as f32 * 0.38) as u32,
            (height as f32 * 0.70) as u32,
            4,
        );
        write_light_grid_capture("window-wall.png", &on_pixels, width, height);
        assert!(
            near[0] > far[0] + 4.0,
            "the window-side wall must be brighter: near {near:?} far {far:?}"
        );
        assert!(
            (near_flat[0] - far[0]).abs() < 40.0,
            "without the grid the wall is flat: near {near_flat:?} far {far:?}"
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; writes target/headless/lightgrid/ninth-light.png"]
    fn froxel_clusters_draw_the_ninth_light() {
        let _guard = super::test_guard();
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the ninth-light capture");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let width = 320_u32;
        let height = 180_u32;
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::new(0.0, 2.0, 0.0), Vector3::new(0.0, 2.0, 24.0)),
            ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
        };
        let mut lights = Vec::new();
        for index in 0..8_u64 {
            lights.push(crate::LocalLight {
                id: RenderId(200 + index),
                kind: crate::LocalLightKind::Point,
                cframe: CFrame::from_position(Vector3::new(-26.0 + index as f32 * 2.0, 2.0, 14.0)),
                color: Color3::new(1.0, 0.0, 0.0),
                brightness: 0.05,
                range: 10.0,
                ..crate::LocalLight::default()
            });
        }
        lights.push(crate::LocalLight {
            id: RenderId(300),
            kind: crate::LocalLightKind::Point,
            cframe: CFrame::from_position(Vector3::new(15.0, 2.0, 18.0)),
            color: Color3::new(0.0, 0.2, 1.0),
            brightness: 20.0,
            range: 16.0,
            ..crate::LocalLight::default()
        });
        let scene = Scene {
            parts: light_grid_room(64.0, 48.0, 16.0, false),
            lights,
            ..Scene::default()
        };
        let base = FrameInput {
            camera: Some(camera),
            scene,
            lighting: black_room_lighting(),
            quality: QualityLevel(7),
            ..FrameInput::default()
        };
        let off = base.build().expect("camera present");
        assert_eq!(off.lights.len(), 4, "quality 7 caps the fallback list");
        let off_pixels = renderer
            .render_to_rgba(&off, width, height)
            .expect("capped render");
        let on = FrameInput {
            light_grid: crate::LightGridSettings {
                enabled: true,
                ..crate::LightGridSettings::default()
            },
            ..base
        }
        .build()
        .expect("camera present");
        assert_eq!(on.lights.len(), 9, "the froxel lists keep all nine");
        let on_pixels = renderer
            .render_to_rgba(&on, width, height)
            .expect("cluster render");
        // The camera's right axis points at world -X, so the blue light at
        // world +X appears on the left of the screen.
        let x = (width as f32 * 0.25) as u32;
        let y = (height as f32 * 0.65) as u32;
        let patch_off = patch_mean(&off_pixels, width, x, y, 5);
        let patch_on = patch_mean(&on_pixels, width, x, y, 5);
        write_light_grid_capture("ninth-light.png", &on_pixels, width, height);
        assert!(
            patch_on[2] > patch_off[2] + 15.0,
            "the ninth light must reach the wall: off {patch_off:?} on {patch_on:?}"
        );
    }

    fn pixel_luminance(pixels: &[u8], width: usize, x: usize, y: usize) -> f32 {
        let index = (y * width + x) * 4;
        0.2126 * pixels[index] as f32 / 255.0
            + 0.7152 * pixels[index + 1] as f32 / 255.0
            + 0.0722 * pixels[index + 2] as f32 / 255.0
    }
}
