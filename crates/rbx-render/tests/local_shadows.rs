//! Deterministic captures for local-light shadow maps.
//!
//! These render offscreen on the machine's GPU; they are `#[ignore]`d and run
//! with `cargo test -p rbx-render --test local_shadows -- --ignored`.

use rbx_math::{CFrame, Color3, Vector2, Vector3};
use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
use rbx_render::{
    Appearance, Camera, FrameInput, Geometry, Lighting, LocalLight, LocalLightKind, PartShape,
    QualityLevel, RenderId, RenderSnapshot, Scene, ScenePart, Technology,
};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 96;

fn camera_for(width: u32, height: u32) -> Camera {
    Camera {
        cframe: CFrame::look_at(Vector3::new(14.0, 11.0, 14.0), Vector3::new(0.0, 1.0, 0.0)),
        ..Camera::with_viewport(Vector2::new(width as f32, height as f32))
    }
}

fn camera() -> Camera {
    camera_for(WIDTH, HEIGHT)
}

fn block(id: u64, position: Vector3, size: Vector3, casts_shadow: bool) -> ScenePart {
    ScenePart {
        id: RenderId(id),
        path: format!("Workspace.Part{id}"),
        cframe: CFrame::new(position.x, position.y, position.z),
        geometry: Geometry::Primitive {
            shape: PartShape::Block,
            size,
        },
        appearance: Appearance {
            cast_shadow: casts_shadow,
            ..Appearance::default()
        },
        ..ScenePart::default()
    }
}

fn floor() -> ScenePart {
    block(
        1,
        Vector3::new(0.0, -0.5, 0.0),
        Vector3::new(26.0, 1.0, 26.0),
        false,
    )
}

fn pole() -> ScenePart {
    block(
        2,
        Vector3::new(0.0, 3.0, 0.0),
        Vector3::new(1.0, 6.0, 1.0),
        true,
    )
}

fn point_light(shadows: bool) -> LocalLight {
    LocalLight {
        id: RenderId(10),
        kind: LocalLightKind::Point,
        brightness: 4.0,
        color: Color3::new(1.0, 1.0, 1.0),
        shadows,
        range: 22.0,
        cframe: CFrame::new(0.0, 7.0, 0.0),
        ..LocalLight::default()
    }
}

fn spot_light(shadows: bool) -> LocalLight {
    LocalLight {
        id: RenderId(11),
        kind: LocalLightKind::Spot,
        brightness: 4.0,
        color: Color3::new(1.0, 1.0, 1.0),
        shadows,
        range: 22.0,
        angle: 80.0,
        cframe: CFrame::look_at(Vector3::new(0.0, 9.0, 0.0), Vector3::ZERO),
        ..LocalLight::default()
    }
}

fn light_only_lighting() -> Lighting {
    Lighting {
        technology: Technology::Future,
        brightness: 0.0,
        ambient: Color3::new(0.0, 0.0, 0.0),
        outdoor_ambient: Color3::new(0.0, 0.0, 0.0),
        global_shadows: false,
        shadow_softness: 1.0,
        environment_diffuse_scale: 0.0,
        environment_specular_scale: 0.0,
        clock_time: 12.0,
        ..Lighting::default()
    }
}

fn snapshot_at(camera: Camera, scene: Scene, lighting: Lighting) -> RenderSnapshot {
    FrameInput {
        camera: Some(camera),
        scene,
        lighting,
        quality: QualityLevel(21),
        ..FrameInput::default()
    }
    .build()
    .expect("camera present")
}

fn snapshot(scene: Scene, lighting: Lighting) -> RenderSnapshot {
    snapshot_at(camera(), scene, lighting)
}

fn luminance(pixels: &[u8]) -> Vec<f32> {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| 0.2126 * pixel[0] as f32 + 0.7152 * pixel[1] as f32 + 0.0722 * pixel[2] as f32)
        .collect()
}

fn render(renderer: &mut GpuRenderer, snapshot: &RenderSnapshot) -> Vec<u8> {
    renderer
        .render_to_rgba(snapshot, WIDTH, HEIGHT)
        .expect("render succeeds")
}

#[test]
#[ignore = "requires a GPU adapter"]
fn point_light_above_a_pole_casts_a_soft_shadow() {
    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the local shadow capture");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let scene = |shadows| Scene {
        parts: vec![floor(), pole()],
        lights: vec![point_light(shadows)],
        ..Scene::default()
    };
    let lit = luminance(&render(
        &mut renderer,
        &snapshot(scene(false), light_only_lighting()),
    ));
    let shadowed = luminance(&render(
        &mut renderer,
        &snapshot(scene(true), light_only_lighting()),
    ));
    let mut darkened = 0_usize;
    let mut partial = 0_usize;
    let mut maximum = 0.0_f32;
    for (lit, shadow) in lit.iter().zip(&shadowed) {
        let drop = lit - shadow;
        if drop > 4.0 {
            darkened += 1;
        }
        if drop > 6.0 && drop < 0.75 * lit.max(1.0) {
            partial += 1;
        }
        maximum = maximum.max(drop);
    }
    assert!(
        darkened > 24,
        "the point light did not darken a floor region: {darkened} pixels"
    );
    assert!(
        maximum > 30.0,
        "the point shadow is too faint: maximum drop {maximum}"
    );
    assert!(
        partial > 2,
        "the point shadow has no soft edge: {partial} partial pixels"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn spot_light_without_shadows_is_bit_identical() {
    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the spot shadow capture");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let scene = Scene {
        parts: vec![floor(), pole()],
        lights: vec![spot_light(false)],
        ..Scene::default()
    };
    let input = snapshot(scene.clone(), light_only_lighting());
    let unshadowed = render(&mut renderer, &input);
    let mut feature_off = input.clone();
    feature_off.quality.local_light_shadows = false;
    assert_eq!(
        unshadowed,
        render(&mut renderer, &feature_off),
        "Shadows = false did not match the feature-off frame"
    );
    let shadowed = render(
        &mut renderer,
        &snapshot(
            Scene {
                lights: vec![spot_light(true)],
                ..scene
            },
            light_only_lighting(),
        ),
    );
    assert_ne!(
        unshadowed, shadowed,
        "a shadow-casting spot light produced no change"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn sun_shadow_still_works_with_local_shadows_on() {
    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the sun shadow capture");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let lighting = Lighting {
        technology: Technology::Future,
        brightness: 1.0,
        ambient: Color3::new(0.0, 0.0, 0.0),
        outdoor_ambient: Color3::new(0.0, 0.0, 0.0),
        environment_diffuse_scale: 0.0,
        environment_specular_scale: 0.0,
        clock_time: 12.0,
        geographic_latitude: 0.0,
        ..Lighting::default()
    };
    let mut dim = point_light(true);
    dim.brightness = 0.1;
    let scene = |caster_shadow: bool| Scene {
        parts: vec![
            floor(),
            block(
                3,
                Vector3::new(3.0, 4.0, 0.0),
                Vector3::new(2.0, 2.0, 2.0),
                caster_shadow,
            ),
        ],
        lights: vec![dim],
        ..Scene::default()
    };
    let lit = luminance(&render(&mut renderer, &snapshot(scene(false), lighting)));
    let shadowed = luminance(&render(&mut renderer, &snapshot(scene(true), lighting)));
    let drop: f32 = lit
        .iter()
        .zip(&shadowed)
        .map(|(lit, shadow)| (lit - shadow).max(0.0))
        .sum();
    assert!(
        drop > 20.0,
        "the sun shadow did not survive with local shadows on: drop {drop}"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn local_shadows_off_is_bit_identical() {
    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the local-shadow identity capture");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let input = snapshot(
        Scene {
            parts: vec![floor(), pole()],
            lights: vec![point_light(false)],
            ..Scene::default()
        },
        light_only_lighting(),
    );
    let mut off = input.clone();
    off.quality.local_light_shadows = false;
    assert_eq!(
        render(&mut renderer, &input),
        render(&mut renderer, &off),
        "the feature-off path differs from a frame without shadow-casting lights"
    );
}

#[test]
#[ignore = "requires a GPU adapter; writes target/headless/local-shadows/*.png"]
fn local_shadow_screenshots() {
    use std::io::Cursor;

    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the local shadow screenshot");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let width = 320_u32;
    let height = 240_u32;
    let scene = |shadows| Scene {
        parts: vec![floor(), pole()],
        lights: vec![point_light(shadows)],
        ..Scene::default()
    };
    let lit = renderer
        .render_to_rgba(
            &snapshot_at(
                camera_for(width, height),
                scene(false),
                light_only_lighting(),
            ),
            width,
            height,
        )
        .expect("lit render succeeds");
    let shadowed = renderer
        .render_to_rgba(
            &snapshot_at(
                camera_for(width, height),
                scene(true),
                light_only_lighting(),
            ),
            width,
            height,
        )
        .expect("shadowed render succeeds");
    let lit_again = renderer
        .render_to_rgba(
            &snapshot_at(
                camera_for(width, height),
                scene(false),
                light_only_lighting(),
            ),
            width,
            height,
        )
        .expect("second lit render succeeds");
    let shadowed_again = renderer
        .render_to_rgba(
            &snapshot_at(
                camera_for(width, height),
                scene(true),
                light_only_lighting(),
            ),
            width,
            height,
        )
        .expect("second shadowed render succeeds");
    assert_eq!(lit, lit_again, "the lit capture is not deterministic");
    assert_eq!(
        shadowed, shadowed_again,
        "the local shadow capture is not deterministic"
    );
    let darkened = luminance(&lit)
        .iter()
        .zip(luminance(&shadowed))
        .filter(|(lit, shadow)| *lit - shadow > 4.0)
        .count();
    assert!(darkened > 0, "the screenshot would show no shadow");
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/headless/local-shadows");
    std::fs::create_dir_all(&directory).expect("screenshot directory");
    let write = |name: &str, pixels: &[u8]| {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer.write_image_data(pixels).expect("png data");
            writer.finish().expect("png finish");
        }
        let path = directory.join(name);
        std::fs::write(&path, bytes).expect("screenshot written");
        println!("wrote {}", path.display());
    };
    write("point-lit.png", &lit);
    write("point-shadowed.png", &shadowed);
}

#[test]
#[ignore = "requires a GPU adapter"]
fn ambient_occlusion_composes_without_touching_direct_light() {
    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the AO composition capture");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let input = snapshot(
        Scene {
            parts: vec![floor(), pole()],
            lights: vec![point_light(true)],
            ..Scene::default()
        },
        light_only_lighting(),
    );
    assert!(
        input.quality.ambient_occlusion.enabled,
        "the Future tier should enable the SSAO chain"
    );
    let mut without_ao = input.clone();
    without_ao.quality.ambient_occlusion.enabled = false;
    // The local-only lighting has zero ambient, so AO (which scales the flat
    // ambient only) must not change the direct light or its shadow.
    assert_eq!(
        render(&mut renderer, &input),
        render(&mut renderer, &without_ao),
        "ambient occlusion changed a scene with no ambient term"
    );
}
