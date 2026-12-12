//! Deterministic spec vectors V1–V16 from `docs/spec/rendering.md` §4.
#![allow(clippy::excessive_precision)]

use rbx_math::{CFrame, Color3, NormalId, Vector2, Vector3};
use rbx_render::{
    Appearance, Atmosphere, Bloom, Camera, ColorCorrection, DecalPlacement, DecalUv, DepthOfField,
    FieldOfViewMode, Fog, FrameInput, Geometry, Highlight, Insets, LightAttenuationMode,
    LocalLight, LocalLightKind, OrthographicMode, PartShape, ProjectionType, QualityLevel,
    RenderId, RenderSnapshot, Scene, ScenePart, TextureUv, Viewport, clamp_light_angle,
    clamp_light_range, decal_sample_uv, decal_uv, effective_transparency, face_basis,
    face_coordinates, falloff, primitive_mesh, spot_cone, sun_direction, texture_st, texture_uv,
};

const TOL: f32 = 1e-6;

fn near(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual} (tolerance {tolerance})"
    );
}

fn near64(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual} (tolerance {tolerance})"
    );
}

fn vec3_near(actual: Vector3, expected: Vector3, tolerance: f32) {
    near(actual.x, expected.x, tolerance);
    near(actual.y, expected.y, tolerance);
    near(actual.z, expected.z, tolerance);
}

fn color_near(actual: Color3, expected: Color3, tolerance: f32) {
    near(actual.r, expected.r, tolerance);
    near(actual.g, expected.g, tolerance);
    near(actual.b, expected.b, tolerance);
}

fn camera_identity(fov: f32, mode: FieldOfViewMode) -> Camera {
    Camera {
        cframe: CFrame::IDENTITY,
        viewport: Viewport::new(Vector2::new(800.0, 600.0)),
        field_of_view: fov,
        field_of_view_mode: mode,
        ..Camera::default()
    }
}

fn part(id: u64, path: &str, position: Vector3, transparency: f32) -> ScenePart {
    ScenePart {
        id: RenderId(id),
        path: path.to_owned(),
        creation_order: id,
        cframe: CFrame::from_position(position),
        geometry: Geometry::Primitive {
            shape: PartShape::Block,
            size: Vector3::new(1.0, 1.0, 1.0),
        },
        appearance: Appearance {
            transparency,
            ..Appearance::default()
        },
        ..ScenePart::default()
    }
}

fn snapshot_for(parts: Vec<ScenePart>) -> RenderSnapshot {
    let camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    FrameInput {
        camera: Some(camera),
        scene: Scene {
            parts,
            ..Scene::default()
        },
        ..FrameInput::default()
    }
    .build()
    .unwrap()
}

#[test]
fn v1_field_of_view_mode_conversions() {
    let viewport = Vector2::new(800.0, 600.0);
    let rows = [
        (
            FieldOfViewMode::Vertical,
            0.700_207_538_f64,
            0.933_610_051_f64,
            70.0_f64,
            86.067_1,
            98.814_2,
            86.067_1,
        ),
        (
            FieldOfViewMode::Diagonal,
            0.420_124_523,
            0.560_166_031,
            45.576_9,
            58.512_1,
            70.0,
            58.512_1,
        ),
        (
            FieldOfViewMode::MaxAxis,
            0.525_155_654,
            0.700_207_538,
            55.412_9,
            70.0,
            82.388_7,
            70.0,
        ),
    ];
    for (mode, tan_v, tan_h, vertical, horizontal, diagonal, max_axis) in rows {
        let camera = Camera {
            field_of_view: 70.0,
            field_of_view_mode: mode,
            viewport: Viewport::new(viewport),
            ..Camera::default()
        };
        let tangents = camera.fov_tangents();
        near64(tangents.tan_v, tan_v, 1e-9);
        near64(tangents.tan_h, tan_h, 1e-9);
        near64(camera.vertical_field_of_view(), vertical, 1e-4);
        near64(camera.horizontal_field_of_view(), horizontal, 1e-4);
        near64(camera.diagonal_field_of_view(), diagonal, 1e-4);
        near64(camera.max_axis_field_of_view(), max_axis, 1e-4);
    }

    let write_rows = [
        (FieldOfViewMode::Vertical, true, 45.576_9_f32, 70.0_f64),
        (FieldOfViewMode::Vertical, false, 55.412_9, 70.0),
        (FieldOfViewMode::MaxAxis, false, 70.0, 70.0),
        (FieldOfViewMode::MaxAxis, true, 58.512_1, 70.0),
        (FieldOfViewMode::Diagonal, false, 82.388_7, 70.0),
    ];
    for (mode, diagonal_write, expected_fov, expected_readback) in write_rows {
        let mut camera = Camera {
            field_of_view: 70.0,
            field_of_view_mode: mode,
            viewport: Viewport::new(viewport),
            ..Camera::default()
        };
        if diagonal_write {
            camera.set_diagonal_field_of_view(70.0);
            near(camera.field_of_view, expected_fov, 1e-4);
            near64(camera.diagonal_field_of_view(), expected_readback, 1e-4);
        } else {
            camera.set_max_axis_field_of_view(70.0);
            near(camera.field_of_view, expected_fov, 1e-4);
            near64(camera.max_axis_field_of_view(), expected_readback, 1e-4);
        }
    }
    let mut camera = Camera {
        viewport: Viewport::new(viewport),
        ..Camera::default()
    };
    camera.set_max_axis_field_of_view(86.067_1);
    near(camera.field_of_view, 70.0, 1e-4);
    near64(camera.max_axis_field_of_view(), 86.067_1, 1e-4);

    camera.field_of_view = 0.0;
    assert_eq!(camera.field_of_view_value(), 1.0);
    camera.field_of_view = 200.0;
    assert_eq!(camera.field_of_view_value(), 120.0);
}

#[test]
fn v2_perspective_projection_and_insets() {
    let rows = [
        (
            FieldOfViewMode::Vertical,
            Vector3::new(0.0, 0.0, -10.0),
            (400.0, 300.0, 10.0, true),
        ),
        (
            FieldOfViewMode::Vertical,
            Vector3::new(4.0, 3.0, -10.0),
            (520.0, 210.0, 10.0, true),
        ),
        (
            FieldOfViewMode::Vertical,
            Vector3::new(-4.0, -3.0, -10.0),
            (280.0, 390.0, 10.0, true),
        ),
        (
            FieldOfViewMode::Diagonal,
            Vector3::new(4.0, 3.0, -10.0),
            (600.0, 150.0, 10.0, true),
        ),
        (
            FieldOfViewMode::Diagonal,
            Vector3::new(-4.0, -3.0, -10.0),
            (200.0, 450.0, 10.0, true),
        ),
        (
            FieldOfViewMode::MaxAxis,
            Vector3::new(4.0, 3.0, -10.0),
            (560.0, 180.0, 10.0, true),
        ),
        (
            FieldOfViewMode::MaxAxis,
            Vector3::new(-4.0, -3.0, -10.0),
            (240.0, 420.0, 10.0, true),
        ),
    ];
    for (mode, point, expected) in rows {
        let camera = camera_identity(90.0, mode);
        let projected = camera.world_to_viewport_point(point);
        near(projected.x, expected.0, 1e-4);
        near(projected.y, expected.1, 1e-4);
        near(projected.depth, expected.2, 1e-4);
        assert_eq!(projected.on_screen, expected.3);
    }
    let camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    let behind = camera.world_to_viewport_point(Vector3::new(0.0, 0.0, 10.0));
    assert!(behind.x.is_nan() && behind.y.is_nan());
    near(behind.depth, -10.0, 1e-6);
    assert!(!behind.on_screen);

    let mut camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    camera.viewport = Viewport::with_insets(
        Vector2::new(800.0, 600.0),
        Insets::new(10.0, 20.0),
        Insets::new(0.0, 36.0),
    );
    let point = Vector3::new(4.0, 3.0, -10.0);
    let viewport_point = camera.world_to_viewport_point(point);
    near(viewport_point.x, 510.0, 1e-4);
    near(viewport_point.y, 190.0, 1e-4);
    let screen_point = camera.world_to_screen_point(point);
    near(screen_point.x, 510.0, 1e-4);
    near(screen_point.y, 154.0, 1e-4);
    assert_eq!(camera.viewport_size(), Vector2::new(790.0, 580.0));
}

#[test]
fn v3_screen_and_viewport_rays() {
    let camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    let centre = camera.viewport_point_to_ray(400.0, 300.0, 0.0);
    vec3_near(centre.origin, Vector3::ZERO, 1e-6);
    vec3_near(centre.direction, Vector3::new(0.0, 0.0, -1.0), 1e-6);

    let depth = camera.viewport_point_to_ray(400.0, 300.0, 5.0);
    vec3_near(depth.origin, Vector3::new(0.0, 0.0, -5.0), 1e-6);
    vec3_near(depth.direction, Vector3::new(0.0, 0.0, -1.0), 1e-6);

    let offset = camera.viewport_point_to_ray(600.0, 300.0, 10.0);
    vec3_near(
        offset.origin,
        Vector3::new(5.547_002, 0.0, -8.320_503),
        1e-5,
    );
    vec3_near(
        offset.direction,
        Vector3::new(0.554_700, 0.0, -0.832_050),
        1e-6,
    );
    let round_trip = camera.world_to_viewport_point(offset.origin);
    near(round_trip.x, 600.0, 1e-4);
    near(round_trip.y, 300.0, 1e-4);
    near(round_trip.depth, 8.320_503, 1e-5);
    assert!(round_trip.on_screen);

    let mut camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    camera.viewport = Viewport::with_insets(
        Vector2::new(800.0, 600.0),
        Insets::ZERO,
        Insets::new(0.0, 36.0),
    );
    let screen = camera.screen_point_to_ray(400.0, 336.0, 5.0);
    let viewport = camera.viewport_point_to_ray(400.0, 300.0, 5.0);
    vec3_near(screen.origin, Vector3::new(0.0, 0.0, -5.0), 1e-6);
    vec3_near(screen.direction, Vector3::new(0.0, 0.0, -1.0), 1e-6);
    vec3_near(screen.origin, viewport.origin, 1e-6);
    vec3_near(screen.direction, viewport.direction, 1e-6);

    let mut camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    camera.viewport = Viewport::with_insets(
        Vector2::new(800.0, 600.0),
        Insets::new(10.0, 20.0),
        Insets::ZERO,
    );
    let ray = camera.viewport_point_to_ray(390.0, 280.0, 5.0);
    vec3_near(ray.origin, Vector3::new(0.0, 0.0, -5.0), 1e-6);
}

#[test]
fn v4_camera_orientation() {
    let mut camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    camera.cframe = CFrame::angles(0.0, std::f32::consts::FRAC_PI_2, 0.0);
    let point = camera.world_to_viewport_point(Vector3::new(-10.0, 0.0, 0.0));
    near(point.x, 400.0, 1e-4);
    near(point.y, 300.0, 1e-4);
    near(point.depth, 10.0, 1e-4);
    assert!(point.on_screen);

    let depth_zero = camera.world_to_viewport_point(Vector3::new(0.0, 0.0, -10.0));
    assert!(depth_zero.x.is_nan() && depth_zero.y.is_nan());
    near(depth_zero.depth, 0.0, 1e-6);
    assert!(!depth_zero.on_screen);

    let outside = camera.world_to_viewport_point(Vector3::new(-10.0, 0.0, 20.0));
    near(outside.x, -200.0, 1e-4);
    near(outside.y, 300.0, 1e-4);
    near(outside.depth, 10.0, 1e-4);
    assert!(!outside.on_screen);
}

#[test]
fn v5_orthographic_projection() {
    let rows = [
        (OrthographicMode::Vertical, (520.0, 210.0)),
        (OrthographicMode::Diagonal, (600.0, 150.0)),
        (OrthographicMode::MaxAxis, (560.0, 180.0)),
        (OrthographicMode::Horizontal, (560.0, 180.0)),
    ];
    for (mode, expected) in rows {
        let camera = Camera {
            cframe: CFrame::IDENTITY,
            viewport: Viewport::new(Vector2::new(800.0, 600.0)),
            projection_type: ProjectionType::Orthographic,
            orthographic_size: 10.0,
            orthographic_mode: mode,
            ..Camera::default()
        };
        let point = camera.world_to_viewport_point(Vector3::new(2.0, 1.5, -10.0));
        near(point.x, expected.0, 1e-4);
        near(point.y, expected.1, 1e-4);
        near(point.depth, 10.0, 1e-4);
        assert!(point.on_screen);
    }
    let camera = Camera {
        cframe: CFrame::IDENTITY,
        viewport: Viewport::new(Vector2::new(800.0, 600.0)),
        projection_type: ProjectionType::Orthographic,
        orthographic_size: 10.0,
        ..Camera::default()
    };
    let ray = camera.viewport_point_to_ray(400.0, 300.0, 5.0);
    vec3_near(ray.origin, Vector3::new(0.0, 0.0, -5.0), 1e-6);
    vec3_near(ray.direction, Vector3::new(0.0, 0.0, -1.0), 1e-6);
}

#[test]
fn v6_sun_and_moon_direction() {
    let rows = [
        (0.0, 0.0, Vector3::new(0.0, -0.917_060, 0.398_749)),
        (6.0, 0.0, Vector3::new(1.0, 0.0, 0.0)),
        (12.0, 0.0, Vector3::new(0.0, 0.917_060, -0.398_749)),
        (18.0, 0.0, Vector3::new(-1.0, 0.0, 0.0)),
        (12.0, 23.5, Vector3::new(0.0, 1.0, 0.0)),
        (12.0, 41.7333, Vector3::new(0.0, 0.949_790, 0.312_887)),
        (14.0, 41.7333, Vector3::new(-0.5, 0.822_543, 0.270_968)),
        (
            9.0,
            41.7333,
            Vector3::new(std::f32::consts::FRAC_1_SQRT_2, 0.671_603, 0.221_245),
        ),
        (
            23.0,
            41.7333,
            Vector3::new(-0.258_819, -0.917_427, -0.302_226),
        ),
        (12.0, 90.0, Vector3::new(0.0, 0.398_749, 0.917_060)),
        (12.0, -90.0, Vector3::new(0.0, -0.398_749, -0.917_060)),
        (14.0, -41.7333, Vector3::new(-0.5, 0.362_799, -0.786_369)),
    ];
    for (clock, latitude, expected) in rows {
        let sun = sun_direction(clock, latitude);
        vec3_near(sun, expected, 1e-6);
        let moon = rbx_render::moon_direction(clock, latitude);
        vec3_near(moon, -expected, 1e-6);
    }
    let default_sun = sun_direction(14.0, 41.7333);
    let elevation = default_sun.y.clamp(-1.0, 1.0).asin().to_degrees();
    near(elevation, 55.34, 0.01);
}

#[test]
fn v7_fog_factor_and_composite() {
    // The reference exponential curve: visibility 1 - 2^-4 tapers to zero
    // across the span, so the fog amount rises faster than a straight line.
    let rows = [
        (100.0, 500.0, 0.0, 0.0),
        (100.0, 500.0, 100.0, 0.0),
        (100.0, 500.0, 200.0, 0.533_333_3),
        (100.0, 500.0, 300.0, 0.8),
        (100.0, 500.0, 500.0, 1.0),
        (100.0, 500.0, 1000.0, 1.0),
        (0.0, 100000.0, 25000.0, 0.533_333_3),
        (0.0, 100000.0, 50000.0, 0.8),
        (0.0, 100000.0, 100000.0, 1.0),
        (500.0, 100.0, 400.0, 0.0),
        (500.0, 100.0, 500.0, 1.0),
        (500.0, 100.0, 1000.0, 1.0),
    ];
    for (start, end, distance, expected) in rows {
        let fog = Fog {
            color: Fog::default().color,
            start,
            end,
        };
        near(fog.factor(distance), expected, TOL);
    }
    let fog = Fog::default();
    let shaded = fog.composite(Color3::new(0.2, 0.1, 0.05), 50000.0);
    color_near(shaded, Color3::new(0.64, 0.62, 0.61), TOL);
}

#[test]
fn v8_local_light_falloff_and_spot_cone() {
    let legacy = [
        (0.0, 1.0),
        (1.0, 0.992_202_759),
        (2.0, 0.968_994_141),
        (4.0, 0.878_906_250),
        (6.0, 0.738_525_391),
        (8.0, 0.562_500_000),
        (12.0, 0.191_406_250),
        (16.0, 0.0),
    ];
    for (distance, expected) in legacy {
        near(
            falloff(LightAttenuationMode::Legacy, 16.0, distance),
            expected,
            TOL,
        );
    }
    let realistic = [
        (0.0, 1.0),
        (1.0, 0.999_969_483),
        (2.0, 0.249_877_945),
        (4.0, 0.062_012_672),
        (6.0, 0.026_690_008),
        (8.0, 0.013_732_910),
        (12.0, 0.003_245_142),
        (16.0, 0.0),
    ];
    for (distance, expected) in realistic {
        near(
            falloff(LightAttenuationMode::Realistic, 16.0, distance),
            expected,
            TOL,
        );
    }
    near(
        falloff(LightAttenuationMode::Legacy, 200.0, 100.0),
        falloff(LightAttenuationMode::Legacy, 120.0, 100.0),
        TOL,
    );
    for distance in [0.0, 1.0, 8.0, 16.0, 120.0] {
        near(
            falloff(LightAttenuationMode::Legacy, 0.0, distance),
            0.0,
            TOL,
        );
    }
    near(
        2.0 * falloff(LightAttenuationMode::Legacy, 16.0, 8.0),
        1.125,
        TOL,
    );

    let cone: [(f32, f32); 6] = [
        (0.0, 1.0),
        (15.0, 1.0),
        (25.0, 1.0),
        (27.5, 0.531_419),
        (30.0, 0.0),
        (45.0, 0.0),
    ];
    for (theta, expected) in cone {
        near(spot_cone(60.0, theta.to_radians()), expected, 1e-6);
    }
    near(spot_cone(180.0, 85.0_f32.to_radians()), 1.0, TOL);
    near(spot_cone(180.0, 90.0_f32.to_radians()), 0.0, TOL);
    near(spot_cone(30.0, 10.0_f32.to_radians()), 1.0, TOL);
    near(spot_cone(30.0, 15.0_f32.to_radians()), 0.0, TOL);
}

#[test]
fn v9_effective_transparency_and_sorting() {
    let rows = [
        (0.0, 0.5),
        (0.25, 0.625),
        (0.5, 0.75),
        (0.75, 0.875),
        (1.0, 1.0),
    ];
    for (modifier, expected) in rows {
        near(effective_transparency(0.5, modifier), expected, TOL);
    }
    near(effective_transparency(0.0, 1.0), 1.0, TOL);
    near(effective_transparency(1.0, 0.0), 1.0, TOL);

    let parts = |transparency: f32| {
        vec![
            part(
                1,
                "Workspace.A",
                Vector3::new(0.0, 0.0, -10.0),
                transparency,
            ),
            part(
                2,
                "Workspace.B",
                Vector3::new(0.0, 0.0, -20.0),
                transparency,
            ),
            part(3, "Workspace.C", Vector3::new(0.0, 0.0, -5.0), transparency),
        ]
    };
    let transparent = snapshot_for(parts(0.5));
    let ids: Vec<u64> = transparent
        .transparent
        .iter()
        .map(|item| item.id.0)
        .collect();
    assert_eq!(ids, vec![2, 1, 3]);
    assert!(transparent.opaque.is_empty());

    let opaque = snapshot_for(parts(0.0));
    let ids: Vec<u64> = opaque.opaque.iter().map(|item| item.id.0).collect();
    assert_eq!(ids, vec![3, 1, 2]);
    assert!(opaque.transparent.is_empty());

    let tied = snapshot_for(vec![
        part(1, "Workspace.A", Vector3::new(0.0, 0.0, -10.0), 0.5),
        part(2, "Workspace.B", Vector3::new(0.0, 0.0, -10.0), 0.5),
    ]);
    let ids: Vec<u64> = tied.transparent.iter().map(|item| item.id.0).collect();
    assert_eq!(ids, vec![1, 2]);

    let mut decal_part = part(9, "Workspace.Decal", Vector3::new(0.0, 0.0, -10.0), 0.0);
    decal_part.decals = vec![
        DecalPlacement {
            id: RenderId(91),
            path: "Workspace.Decal.Three".to_owned(),
            z_index: 3,
            ..DecalPlacement::default()
        },
        DecalPlacement {
            id: RenderId(92),
            path: "Workspace.Decal.One".to_owned(),
            z_index: 1,
            ..DecalPlacement::default()
        },
        DecalPlacement {
            id: RenderId(93),
            path: "Workspace.Decal.Two".to_owned(),
            z_index: 2,
            ..DecalPlacement::default()
        },
    ];
    let snapshot = snapshot_for(vec![decal_part]);
    let z_indices: Vec<i32> = snapshot.opaque[0]
        .decals
        .iter()
        .map(|decal| decal.z_index)
        .collect();
    assert_eq!(z_indices, vec![1, 2, 3]);
}

#[test]
fn v10_color_correction() {
    let correction = ColorCorrection {
        brightness: 0.1,
        contrast: 0.2,
        saturation: 0.5,
        tint: Color3::new(1.0, 0.8, 0.6),
        lut_intensity: 1.0,
    };
    let result = correction.apply(Color3::new(0.5, 0.25, 0.75));
    color_near(result, Color3::new(0.696_450, 0.217_160, 0.727_870), 1e-6);

    let cases = [
        (
            Color3::new(0.8, 0.8, 0.8),
            ColorCorrection {
                saturation: -1.0,
                ..ColorCorrection::default()
            },
            Color3::new(0.8, 0.8, 0.8),
        ),
        (
            Color3::new(0.8, 0.2, 0.4),
            ColorCorrection {
                brightness: -0.5,
                ..ColorCorrection::default()
            },
            Color3::new(0.3, 0.0, 0.0),
        ),
        (
            Color3::new(1.0, 1.0, 1.0),
            ColorCorrection {
                brightness: -1.0,
                ..ColorCorrection::default()
            },
            Color3::new(0.0, 0.0, 0.0),
        ),
        (
            Color3::new(0.0, 0.0, 0.0),
            ColorCorrection {
                brightness: 1.0,
                ..ColorCorrection::default()
            },
            Color3::new(1.0, 1.0, 1.0),
        ),
    ];
    for (input, correction, expected) in cases {
        color_near(correction.apply(input), expected, TOL);
    }
}

#[test]
fn v11_bloom_threshold() {
    let bloom = Bloom {
        threshold: 0.95,
        intensity: 0.4,
        size: 0.0,
    };
    // The reference knee is `max(peak - Threshold, 0) / (peak + 0.001)` on
    // the maximum channel, not a luminance.
    let white_weight = (1.0 - 0.95) / 1.001;
    let white = bloom.bright_pass(Color3::new(1.0, 1.0, 1.0));
    color_near(
        white,
        Color3::new(white_weight, white_weight, white_weight),
        TOL,
    );
    color_near(
        bloom.contribution(white),
        Color3::new(white_weight * 0.4, white_weight * 0.4, white_weight * 0.4),
        1e-6,
    );
    // `(1, 0.9, 0.8)` has luminance 0.914 but a maximum channel of 1, so the
    // reference bright pass admits it.
    color_near(
        bloom.bright_pass(Color3::new(1.0, 0.9, 0.8)),
        Color3::new(white_weight, 0.9 * white_weight, 0.8 * white_weight),
        TOL,
    );
    color_near(
        bloom.bright_pass(Color3::new(0.5, 0.5, 0.5)),
        Color3::new(0.0, 0.0, 0.0),
        TOL,
    );
    let blurred = Bloom {
        size: 24.0,
        ..bloom
    };
    near(blurred.sigma(), 8.0, TOL);
}

#[test]
fn v12_depth_of_field() {
    let dof = DepthOfField {
        focus_distance: 100.0,
        in_focus_radius: 20.0,
        near_intensity: 0.75,
        far_intensity: 0.5,
    };
    let rows = [
        (0.0, 0.75),
        (50.0, 0.281_25),
        (80.0, 0.0),
        (100.0, 0.0),
        (120.0, 0.0),
        (150.0, 0.129_591),
        (200.0, 0.275_336),
        (500.0, 0.488_815),
    ];
    for (distance, expected) in rows {
        near(dof.strength(distance), expected, 1e-6);
    }
    near(dof.blur_sigma(150.0), 24.0 * 0.129_591, 1e-5);
    assert_eq!(dof.strength(80.0), 0.0);
}

#[test]
fn v13_decal_and_texture_uvs() {
    let size = Vector3::new(8.0, 6.0, 2.0);
    let basis = face_basis(NormalId::Front, size);
    let points = [
        (
            Vector3::new(4.0, 3.0, -1.0),
            Vector2::new(0.0, 0.0),
            Vector2::new(0.0, 0.0),
        ),
        (
            Vector3::new(4.0, -3.0, -1.0),
            Vector2::new(0.0, 6.0),
            Vector2::new(0.0, 1.0),
        ),
        (
            Vector3::new(-4.0, 3.0, -1.0),
            Vector2::new(8.0, 0.0),
            Vector2::new(1.0, 0.0),
        ),
        (
            Vector3::new(-4.0, -3.0, -1.0),
            Vector2::new(8.0, 6.0),
            Vector2::new(1.0, 1.0),
        ),
        (
            Vector3::new(0.0, 0.0, -1.0),
            Vector2::new(4.0, 3.0),
            Vector2::new(0.5, 0.5),
        ),
    ];
    for (point, face_coordinates_expected, decal_expected) in points {
        let coordinates = face_coordinates(basis, point);
        near(coordinates.x, face_coordinates_expected.x, TOL);
        near(coordinates.y, face_coordinates_expected.y, TOL);
        let uv = decal_uv(NormalId::Front, size, point, DecalUv::default());
        near(uv.x, decal_expected.x, TOL);
        near(uv.y, decal_expected.y, TOL);
    }

    let texture = TextureUv {
        rotation: 0.0,
        studs_per_tile: Vector2::new(2.0, 2.0),
        offset_studs: Vector2::ZERO,
    };
    let texture_rows = [
        (Vector3::new(4.0, 3.0, -1.0), Vector2::new(0.0, 0.0)),
        (Vector3::new(3.0, 2.0, -1.0), Vector2::new(0.5, 0.5)),
        (Vector3::new(2.0, 1.0, -1.0), Vector2::new(1.0, 1.0)),
        (Vector3::new(0.0, 0.0, -1.0), Vector2::new(2.0, 1.5)),
    ];
    for (point, expected_st) in texture_rows {
        let st = texture_st(NormalId::Front, size, point, texture);
        near(st.x, expected_st.x, TOL);
        near(st.y, expected_st.y, TOL);
        let wrapped = texture_uv(NormalId::Front, size, point, texture);
        near(wrapped.x, expected_st.x.rem_euclid(1.0), TOL);
        near(wrapped.y, expected_st.y.rem_euclid(1.0), TOL);
    }
    let offset_texture = TextureUv {
        offset_studs: Vector2::new(0.5, 0.0),
        ..texture
    };
    let st = texture_st(
        NormalId::Front,
        size,
        Vector3::new(3.5, 3.0, -1.0),
        offset_texture,
    );
    near(st.x, 0.0, TOL);
    near(st.y, 0.0, TOL);

    let scaled = DecalUv {
        uv_scale: Vector2::new(2.0, 2.0),
        ..DecalUv::default()
    };
    let uv = decal_sample_uv(NormalId::Front, size, Vector3::new(0.0, 0.0, -1.0), scaled);
    near(uv.x, 1.0, TOL);
    near(uv.y, 1.0, TOL);

    let rotated = DecalUv {
        rotation: 90.0,
        ..DecalUv::default()
    };
    let top_left = decal_sample_uv(NormalId::Front, size, Vector3::new(4.0, 3.0, -1.0), rotated);
    near(top_left.x, 0.0, TOL);
    near(top_left.y, 1.0, TOL);
    let top_right = decal_sample_uv(
        NormalId::Front,
        size,
        Vector3::new(-4.0, 3.0, -1.0),
        rotated,
    );
    near(top_right.x, 0.0, TOL);
    near(top_right.y, 0.0, TOL);
}

fn vertex_with_position(mesh: &rbx_render::MeshData, target: Vector3) -> usize {
    mesh.positions
        .iter()
        .position(|position| (*position - target).magnitude() < 1e-5)
        .unwrap_or_else(|| panic!("no vertex at {target:?}"))
}

#[test]
fn v14_primitive_geometry() {
    let size = Vector3::new(4.0, 2.0, 2.0);
    let block = primitive_mesh(PartShape::Block, size);
    assert_eq!(block.triangle_count(), 12);
    assert_eq!(
        block.bounds,
        rbx_render::Bounds::from_center_size(Vector3::ZERO, size)
    );

    let ball = primitive_mesh(PartShape::Ball, size);
    let index = vertex_with_position(&ball, Vector3::new(2.0, 0.0, 0.0));
    vec3_near(ball.normals[index], Vector3::X_AXIS, 1e-5);
    let index = vertex_with_position(&ball, Vector3::new(0.0, 1.0, 0.0));
    vec3_near(ball.normals[index], Vector3::Y_AXIS, 1e-5);

    let cylinder = primitive_mesh(PartShape::Cylinder, size);
    near(cylinder.bounds.min.x, -2.0, 1e-5);
    near(cylinder.bounds.max.x, 2.0, 1e-5);
    let index = vertex_with_position(&cylinder, Vector3::new(2.0, 1.0, 0.0));
    vec3_near(cylinder.normals[index], Vector3::Y_AXIS, 1e-5);

    let wedge = primitive_mesh(PartShape::Wedge, size);
    for target in [
        Vector3::new(2.0, -1.0, -1.0),
        Vector3::new(-2.0, -1.0, -1.0),
        Vector3::new(2.0, 1.0, 1.0),
        Vector3::new(-2.0, 1.0, 1.0),
    ] {
        let _ = vertex_with_position(&wedge, target);
    }
    for (position, normal) in wedge.positions.iter().zip(&wedge.normals) {
        if (*normal
            - Vector3::new(
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                -std::f32::consts::FRAC_1_SQRT_2,
            ))
        .magnitude()
            < 1e-5
        {
            near(position.y - position.z, 0.0, 1e-5);
        }
    }
    let narrow = primitive_mesh(PartShape::Wedge, Vector3::new(4.0, 1.0, 2.0));
    let expected_normal = Vector3::new(0.0, 0.894_427, -0.447_214);
    assert!(
        narrow
            .normals
            .iter()
            .any(|normal| (*normal - expected_normal).magnitude() < 1e-5)
    );

    let corner = primitive_mesh(PartShape::CornerWedge, size);
    let _ = vertex_with_position(&corner, Vector3::new(2.0, 1.0, 1.0));
    near(corner.bounds.min.y, -1.0, 1e-5);
    let mut bottom_area = 0.0_f32;
    for triangle in 0..corner.triangle_count() {
        let corners = corner.triangle(triangle).unwrap();
        let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        if normal.y < -1e-6 {
            bottom_area += normal.magnitude() * 0.5;
        }
    }
    near(bottom_area, 8.0, 1e-4);

    let capsule = primitive_mesh(PartShape::Capsule, Vector3::new(2.0, 1.0, 2.0));
    near(capsule.bounds.min.x, -1.0, 1e-5);
    near(capsule.bounds.max.x, 1.0, 1e-5);
    near(capsule.bounds.min.y, -1.0, 1e-5);
    near(capsule.bounds.max.y, 1.0, 1e-5);
}

#[test]
fn v15_atmosphere_extinction() {
    let atmosphere = Atmosphere::default();
    let rows = [
        (0.0, 0.0),
        (100.0, 0.038_730),
        (500.0, 0.179_220),
        (1000.0, 0.326_320),
        (2000.0, 0.546_155),
    ];
    for (distance, expected) in rows {
        near(atmosphere.scatter(distance), expected, TOL);
    }
    near(atmosphere.transmittance(1000.0), 0.673_680, TOL);
}

#[test]
fn v16_highlight_and_light_limits() {
    let highlights: Vec<Highlight> = (0..256)
        .map(|index| Highlight {
            id: RenderId(index),
            ..Highlight::default()
        })
        .collect();
    let camera = camera_identity(90.0, FieldOfViewMode::Vertical);
    let snapshot = FrameInput {
        camera: Some(camera),
        scene: Scene {
            highlights,
            ..Scene::default()
        },
        ..FrameInput::default()
    }
    .build()
    .unwrap();
    assert_eq!(snapshot.highlights.len(), 255);

    let mut highlights: Vec<Highlight> = (0..256)
        .map(|index| Highlight {
            id: RenderId(index),
            ..Highlight::default()
        })
        .collect();
    highlights[0].enabled = false;
    let snapshot = FrameInput {
        camera: Some(camera),
        scene: Scene {
            highlights,
            ..Scene::default()
        },
        ..FrameInput::default()
    }
    .build()
    .unwrap();
    assert_eq!(snapshot.highlights.len(), 254);

    assert_eq!(clamp_light_range(120.0), 120.0);
    assert_eq!(clamp_light_range(121.0), 120.0);
    near(
        falloff(LightAttenuationMode::Legacy, 120.0, 100.0),
        falloff(LightAttenuationMode::Legacy, 121.0, 100.0),
        TOL,
    );
    assert_eq!(clamp_light_angle(181.0), 180.0);
    assert_eq!(clamp_light_angle(-1.0), 0.0);
    let mut light = LocalLight {
        kind: LocalLightKind::Spot,
        angle: 181.0,
        range: 121.0,
        ..LocalLight::default()
    };
    assert_eq!(light.angle_value(), 180.0);
    assert_eq!(light.range_value(), 120.0);
    light.angle = -1.0;
    assert_eq!(light.angle_value(), 0.0);
}

// Keep imports that document the whole public vocabulary used by the spec
// vectors; these are referenced here so the test file compiles as a single
// vocabulary check as well.
#[allow(dead_code)]
fn vocabulary() {
    let _ = (
        QualityLevel::AUTOMATIC,
        ProjectionType::Perspective,
        NormalId::Front,
    );
}
