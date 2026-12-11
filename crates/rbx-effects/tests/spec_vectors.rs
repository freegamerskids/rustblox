#![allow(clippy::excessive_precision)]

//! The numeric vectors of `docs/spec/effects.md` §4.

use rbx_effects::enums::{NormalId, TextureMode};
use rbx_effects::{
    AttachmentPair, AttachmentSample, BeamProperties, BlastEvent, BlastWorld, Camera, EffectId,
    Effects, EmitterAnchor, ExplosionProperties, ExplosionType, FrameEffects, JointKind,
    JointSnapshot, PartSnapshot, ParticleInstance, SceneInput, TextureSet, TrailProperties,
};
use rbx_math::{
    CFrame, Color3, ColorSequence, ColorSequenceKeypoint, NumberRange, NumberSequence,
    NumberSequenceKeypoint, Vector2, Vector3,
};

const DT: f64 = 1.0 / 60.0;

fn zero() -> Vector3 {
    Vector3::new(0.0, 0.0, 0.0)
}

fn scene_input<'a>(textures: &'a TextureSet) -> SceneInput<'a> {
    SceneInput::new(Camera::default(), zero(), textures)
}

fn attachment(x: f32, y: f32, z: f32) -> EmitterAnchor {
    EmitterAnchor::attachment(CFrame::new(x, y, z))
}

fn particles_of(frame: &FrameEffects, id: EffectId) -> Option<&[ParticleInstance]> {
    frame
        .emitters()
        .find(|frame| frame.id == id)
        .map(|frame| frame.visual.particles.as_slice())
}

fn particle_of(frame: &FrameEffects, id: EffectId) -> ParticleInstance {
    let particles = particles_of(frame, id).expect("emitter frame");
    assert_eq!(particles.len(), 1, "expected exactly one particle");
    particles[0]
}

fn range(min: f32, max: f32) -> NumberRange {
    NumberRange::try_new(min, max).unwrap()
}

fn number_sequence(points: &[(f32, f32)]) -> NumberSequence {
    NumberSequence::from_keypoints(
        points
            .iter()
            .map(|(time, value)| NumberSequenceKeypoint::new(*time, *value))
            .collect(),
    )
    .unwrap()
}

fn color_sequence(points: &[(f32, Color3)]) -> ColorSequence {
    ColorSequence::from_keypoints(
        points
            .iter()
            .map(|(time, value)| ColorSequenceKeypoint::new(*time, *value).unwrap())
            .collect(),
    )
    .unwrap()
}

fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} is not within {tolerance} of {expected}"
    );
}

fn assert_vector(actual: Vector3, expected: Vector3, tolerance: f32) {
    assert_close(actual.x, expected.x, tolerance);
    assert_close(actual.y, expected.y, tolerance);
    assert_close(actual.z, expected.z, tolerance);
}

fn setup_emitter(name: &str) -> (Effects, EffectId, TextureSet) {
    let mut effects = Effects::new(0);
    let id = EffectId::new(1);
    effects.insert_emitter(id, name).unwrap();
    effects.set_emitter_anchor(id, attachment(0.0, 0.0, 0.0));
    (effects, id, TextureSet::new())
}

#[test]
fn v1_natural_emission_count_at_rate() {
    let (mut effects, id, textures) = setup_emitter("Workspace.V1");
    {
        let emitter = effects.emitter_mut(id).unwrap();
        let props = emitter.properties_mut();
        props.rate = 12.0;
        props.lifetime = range(10.0, 10.0);
        props.speed = range(0.0, 0.0);
        props.spread_angle = Vector2::new(0.0, 0.0);
        props.enabled = true;
    }
    let scene = scene_input(&textures);
    let checkpoints = [
        (1_usize, 0_usize),
        (4, 0),
        (5, 1),
        (10, 2),
        (20, 4),
        (60, 12),
    ];
    let mut count = 0;
    for frame in 1..=60 {
        let output = effects.step(DT, &scene);
        count =
            particles_of(&output, id).map_or(0, |particles: &[ParticleInstance]| particles.len());
        for (checkpoint, expected) in checkpoints {
            if frame == checkpoint {
                assert_eq!(count, expected, "frame {frame}");
            }
        }
    }
    assert_eq!(count, 12);

    let (mut effects, id, textures) = setup_emitter("Workspace.V1b");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 12.0;
        props.lifetime = range(1.0, 1.0);
        props.speed = range(0.0, 0.0);
    }
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    let output = effects.step(DT, &scene);
    assert_eq!(
        particles_of(&output, id).map_or(0, |particles: &[ParticleInstance]| particles.len()),
        12
    );
    for _ in 0..59 {
        effects.step(DT, &scene);
    }
    let output = effects.step(DT, &scene);
    assert_eq!(
        particles_of(&output, id).map_or(0, |particles: &[ParticleInstance]| particles.len()),
        12
    );

    let (mut effects, id, textures) = setup_emitter("Workspace.V1c");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 20.0;
        props.lifetime = range(0.5, 0.5);
        props.speed = range(0.0, 0.0);
    }
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    assert_eq!(
        particles_of(&effects.step(DT, &scene), id)
            .map_or(0, |particles: &[ParticleInstance]| particles.len()),
        10
    );
    for _ in 0..59 {
        effects.step(DT, &scene);
    }
    assert_eq!(
        particles_of(&effects.step(DT, &scene), id)
            .map_or(0, |particles: &[ParticleInstance]| particles.len()),
        10
    );

    let (mut effects, id, textures) = setup_emitter("Workspace.V1d");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 3.0;
        props.lifetime = range(10.0, 10.0);
        props.speed = range(0.0, 0.0);
    }
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    assert_eq!(
        particles_of(&effects.step(DT, &scene), id)
            .map_or(0, |particles: &[ParticleInstance]| particles.len()),
        3
    );
    for _ in 0..59 {
        effects.step(DT, &scene);
    }
    assert_eq!(
        particles_of(&effects.step(DT, &scene), id)
            .map_or(0, |particles: &[ParticleInstance]| particles.len()),
        6
    );
}

#[test]
fn v2_emit_clear_and_enabled() {
    let (mut effects, id, textures) = setup_emitter("Workspace.V2");
    let _ = &textures;
    assert_eq!(effects.emit(id, 5), 5);
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 5);

    let (mut effects, id, textures) = setup_emitter("Workspace.V2b");
    let _ = &textures;
    assert_eq!(effects.emit(id, 16), 16);
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 16);

    assert_eq!(effects.emit(id, 0), 0);
    assert_eq!(effects.emit(id, -3), 0);
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 16);

    let (mut effects, id, textures) = setup_emitter("Workspace.V2c");
    let _scene = scene_input(&textures);
    effects.emit(id, 5);
    assert!(effects.clear(id));
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 0);

    let (mut effects, id, textures) = setup_emitter("Workspace.V2d");
    let scene = scene_input(&textures);
    effects.emitter_mut(id).unwrap().properties_mut().enabled = false;
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 0);
    assert_eq!(effects.emit(id, 5), 5);
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 5);
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.enabled = true;
        props.rate = 0.0;
    }
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 5);
    effects.emitter_mut(id).unwrap().properties_mut().rate = 12.0;
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 17);
}

#[test]
fn v3_drag_only_motion() {
    let (mut effects, id, textures) = setup_emitter("Workspace.V3");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(8.0, 8.0);
        props.drag = 1.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    let expected = [
        (30, 5.656_854_2, 3.380_444_8),
        (60, 4.0, 5.770_780_2),
        (120, 2.0, 8.656_170_2),
    ];
    let mut frames = 0;
    for (target, velocity, position) in expected {
        while frames < target {
            effects.step(DT, &scene);
            frames += 1;
        }
        let frame = effects.step(0.0, &scene);
        let particle = particle_of(&frame, id);
        assert_close(particle.velocity.y, velocity, 1e-6);
        assert_close(particle.position.y, position, 1e-6);
    }

    let (mut effects, id, textures) = setup_emitter("Workspace.V3b");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(8.0, 8.0);
        props.drag = 0.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    let particle = particle_of(&effects.step(0.0, &scene), id);
    assert_close(particle.velocity.y, 8.0, 1e-6);
    assert_close(particle.position.y, 8.0, 1e-6);

    let (mut effects, id, textures) = setup_emitter("Workspace.V3c");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(8.0, 8.0);
        props.drag = -1.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    let particle = particle_of(&effects.step(0.0, &scene), id);
    assert_close(particle.velocity.y, 16.0, 1e-6);
    assert_close(particle.position.y, 11.541_560_327, 1e-6);
}

#[test]
fn v4_acceleration_with_drag() {
    let (mut effects, id, textures) = setup_emitter("Workspace.V4");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.acceleration = Vector3::new(0.0, -20.0, 0.0);
        props.drag = 1.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    let expected = [
        (30, -8.451_111_886, -2.234_573_201),
        (60, -14.426_950_409, -8.040_211_008),
        (120, -21.640_425_613, -26.487_266_92),
    ];
    let mut frames = 0;
    for (target, velocity, position) in expected {
        while frames < target {
            effects.step(DT, &scene);
            frames += 1;
        }
        let particle = particle_of(&effects.step(0.0, &scene), id);
        assert_close(particle.velocity.y, velocity, 1e-6);
        assert_close(particle.position.y, position, 1e-6);
    }

    let (mut effects, id, textures) = setup_emitter("Workspace.V4b");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(10.0, 10.0);
        props.emission_direction = NormalId::Right;
        props.acceleration = Vector3::new(0.0, -20.0, 0.0);
        props.drag = 1.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    let particle = particle_of(&effects.step(0.0, &scene), id);
    assert_vector(
        particle.velocity,
        Vector3::new(5.0, -14.426_950_409, 0.0),
        1e-6,
    );
    assert_vector(
        particle.position,
        Vector3::new(7.213_475_204, -8.040_211_008, 0.0),
        1e-6,
    );

    let (mut effects, id, textures) = setup_emitter("Workspace.V4c");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.acceleration = Vector3::new(0.0, -20.0, 0.0);
        props.drag = 0.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    let particle = particle_of(&effects.step(0.0, &scene), id);
    assert_close(particle.velocity.y, -20.0, 1e-6);
    assert_close(particle.position.y, -10.0, 1e-6);

    let (mut effects, id, textures) = setup_emitter("Workspace.V4d");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.acceleration = Vector3::new(0.0, -10.0, 0.0);
        props.drag = 1.0;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    let particle = particle_of(&effects.step(0.0, &scene), id);
    assert_close(particle.velocity.y, -7.213_475_204, 1e-6);
    assert_close(particle.position.y, -4.020_105_504, 1e-6);
}

#[test]
fn v5_wind_as_drag_target() {
    let (mut effects, id, textures) = setup_emitter("Workspace.V5");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.drag = 1.0;
        props.wind_affects_drag = true;
        props.lifetime = range(10.0, 10.0);
    }
    effects.emit(id, 1);
    let scene = SceneInput::new(Camera::default(), Vector3::new(10.0, 0.0, 0.0), &textures);
    let expected = [
        (30, 2.928_932_188, 0.774_444_057),
        (60, 5.0, 2.786_524_796),
        (120, 7.5, 9.179_787_193),
    ];
    let mut frames = 0;
    for (target, velocity, position) in expected {
        while frames < target {
            effects.step(DT, &scene);
            frames += 1;
        }
        let particle = particle_of(&effects.step(0.0, &scene), id);
        assert_close(particle.velocity.x, velocity, 1e-6);
        assert_close(particle.position.x, position, 1e-6);
    }
}

#[test]
fn v6_bezier_beam() {
    let textures = TextureSet::new();
    let scene = scene_input(&textures);
    let mut effects = Effects::new(0);
    let beam_id = EffectId::new(10);
    effects
        .insert_beam(beam_id, BeamProperties::default())
        .unwrap();
    {
        let beam = effects.beam_mut(beam_id).unwrap();
        beam.set_attachments(Some(AttachmentPair::new(
            AttachmentSample::new(1, CFrame::new(0.0, 0.0, 0.0)),
            AttachmentSample::new(2, CFrame::new(0.0, 0.0, 10.0)),
        )));
        let props = beam.properties_mut();
        props.curve_size0 = 2.0;
        props.curve_size1 = -2.0;
        props.segments = 4;
        props.width0 = 1.0;
        props.width1 = 2.0;
        props.color = color_sequence(&[
            (0.0, Color3::new(1.0, 0.0, 0.0)),
            (0.5, Color3::new(0.0, 1.0, 0.0)),
            (1.0, Color3::new(0.0, 0.0, 1.0)),
        ]);
        props.transparency = number_sequence(&[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]);
    }
    let output = effects.step(0.0, &scene);
    let beam = output
        .beams()
        .find(|frame| frame.id == beam_id)
        .expect("beam frame");
    let sections = &beam.visual.cross_sections;
    assert_eq!(sections.len(), 5);
    let positions = [
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.125, 0.0, 1.5625),
        Vector3::new(1.5, 0.0, 5.0),
        Vector3::new(1.125, 0.0, 8.4375),
        Vector3::new(0.0, 0.0, 10.0),
    ];
    let widths = [1.0, 1.25, 1.5, 1.75, 2.0];
    let colors = [
        Color3::new(1.0, 0.0, 0.0),
        Color3::new(0.5, 0.5, 0.0),
        Color3::new(0.0, 1.0, 0.0),
        Color3::new(0.0, 0.5, 0.5),
        Color3::new(0.0, 0.0, 1.0),
    ];
    let transparencies = [0.0, 0.25, 0.5, 0.75, 1.0];
    for (index, section) in sections.iter().enumerate() {
        assert_vector(section.position, positions[index], 1e-6);
        assert_close(section.width, widths[index], 1e-6);
        assert_close(section.color.r, colors[index].r, 1e-6);
        assert_close(section.color.g, colors[index].g, 1e-6);
        assert_close(section.color.b, colors[index].b, 1e-6);
        assert_close(section.transparency, transparencies[index], 1e-6);
    }
    assert_vector(sections[2].left, Vector3::new(1.5, 0.75, 5.0), 1e-6);
    assert_vector(sections[2].right, Vector3::new(1.5, -0.75, 5.0), 1e-6);
}

fn straight_beam(mode: TextureMode, speed: f32) -> (Effects, TextureSet, EffectId) {
    let mut effects = Effects::new(0);
    let id = EffectId::new(20);
    effects.insert_beam(id, BeamProperties::default()).unwrap();
    let beam = effects.beam_mut(id).unwrap();
    beam.set_attachments(Some(AttachmentPair::new(
        AttachmentSample::new(1, CFrame::new(0.0, 0.0, 0.0)),
        AttachmentSample::new(2, CFrame::new(0.0, 0.0, 10.0)),
    )));
    let props = beam.properties_mut();
    props.curve_size0 = 0.0;
    props.curve_size1 = 0.0;
    props.segments = 2;
    props.texture_length = 4.0;
    props.texture_speed = speed;
    props.texture_mode = mode;
    (effects, TextureSet::new(), id)
}

fn beam_uv_values(
    effects: &mut Effects,
    textures: &TextureSet,
    id: EffectId,
    delta: f64,
) -> [f32; 3] {
    let scene = scene_input(textures);
    let output = effects.step(delta, &scene);
    let beam = output
        .beams()
        .find(|frame| frame.id == id)
        .expect("beam frame");
    let sections = &beam.visual.cross_sections;
    [
        sections[0].uv_along,
        sections[1].uv_along,
        sections[2].uv_along,
    ]
}

#[test]
fn v7_beam_texture_coordinates() {
    for (mode, expected) in [
        (TextureMode::Stretch, [0.0, 2.0, 4.0]),
        (TextureMode::Wrap, [0.0, 1.25, 2.5]),
        (TextureMode::Static, [0.0, 1.25, 2.5]),
    ] {
        let (mut effects, textures, id) = straight_beam(mode, 0.0);
        let values = beam_uv_values(&mut effects, &textures, id, 0.0);
        for index in 0..3 {
            assert_close(values[index], expected[index], 1e-6);
        }
    }
    for (mode, expected) in [
        (TextureMode::Stretch, [0.5, 2.5, 4.5]),
        (TextureMode::Wrap, [0.5, 1.75, 3.0]),
        (TextureMode::Static, [0.5, 1.75, 3.0]),
    ] {
        let (mut effects, textures, id) = straight_beam(mode, 1.0);
        let values = beam_uv_values(&mut effects, &textures, id, 0.5);
        for index in 0..3 {
            assert_close(values[index], expected[index], 1e-6);
        }
    }
    for (mode, expected) in [
        (TextureMode::Stretch, [-0.25, 1.75, 3.75]),
        (TextureMode::Wrap, [-0.25, 1.0, 2.25]),
        (TextureMode::Static, [-0.25, 1.0, 2.25]),
    ] {
        let (mut effects, textures, id) = straight_beam(mode, 0.0);
        effects.beam_mut(id).unwrap().set_texture_offset(0.25);
        let values = beam_uv_values(&mut effects, &textures, id, 0.0);
        for index in 0..3 {
            assert_close(values[index], expected[index], 1e-6);
        }
    }
}

fn trail_pair(z: f32) -> AttachmentPair {
    AttachmentPair::new(
        AttachmentSample::new(1, CFrame::new(-1.0, 0.0, z)),
        AttachmentSample::new(2, CFrame::new(1.0, 0.0, z)),
    )
}

fn trail_frame(
    effects: &mut Effects,
    id: EffectId,
    textures: &TextureSet,
) -> rbx_effects::TrailVisual {
    let scene = scene_input(textures);
    let output = effects.step(DT, &scene);
    output
        .trails()
        .find(|frame| frame.id == id)
        .expect("trail frame")
        .visual
        .clone()
}

#[test]
fn v8_trail_segment_lengths() {
    let textures = TextureSet::new();
    let mut effects = Effects::new(0);
    let id = EffectId::new(30);
    effects
        .insert_trail(id, TrailProperties::default())
        .unwrap();
    {
        let props = effects.trail_mut(id).unwrap().properties_mut();
        props.min_length = 0.1;
        props.max_length = 0.0;
        props.lifetime = 5.0;
        props.width_scale = number_sequence(&[(0.0, 1.0), (1.0, 1.0)]);
    }
    effects.set_trail_attachments(id, Some(trail_pair(0.0)));
    let visual = trail_frame(&mut effects, id, &textures);
    assert_eq!(visual.cross_sections.len(), 1);
    assert!(visual.segments.is_empty());
    assert_close(visual.cross_sections[0].width, 2.0, 1e-6);
    for frame in 1..=4 {
        effects.set_trail_attachments(id, Some(trail_pair(frame as f32)));
        let visual = trail_frame(&mut effects, id, &textures);
        assert_eq!(visual.cross_sections.len(), frame as usize + 1);
        assert_eq!(visual.segments.len(), frame as usize);
        for segment in &visual.segments {
            assert_close(segment.length, 1.0, 1e-6);
        }
        for cross_section in &visual.cross_sections {
            assert_close(cross_section.width, 2.0, 1e-6);
        }
    }

    let textures = TextureSet::new();
    let mut effects = Effects::new(0);
    let id = EffectId::new(31);
    effects
        .insert_trail(id, TrailProperties::default())
        .unwrap();
    {
        let props = effects.trail_mut(id).unwrap().properties_mut();
        props.min_length = 0.1;
        props.lifetime = 5.0;
        props.width_scale = number_sequence(&[(0.0, 1.0), (1.0, 1.0)]);
    }
    effects.set_trail_attachments(id, Some(trail_pair(0.0)));
    let _ = trail_frame(&mut effects, id, &textures);
    let counts = [0_usize, 1, 1, 2, 2, 3];
    for (index, expected) in counts.into_iter().enumerate() {
        let frame = index + 1;
        effects.set_trail_attachments(id, Some(trail_pair(frame as f32 * 0.05)));
        let visual = trail_frame(&mut effects, id, &textures);
        assert_eq!(
            visual.segments.len(),
            expected,
            "frame {frame}: {:?}",
            visual.segments
        );
        for segment in &visual.segments {
            assert_close(segment.length, 0.1, 1e-6);
        }
    }

    let textures = TextureSet::new();
    let mut effects = Effects::new(0);
    let id = EffectId::new(32);
    effects
        .insert_trail(id, TrailProperties::default())
        .unwrap();
    {
        let props = effects.trail_mut(id).unwrap().properties_mut();
        props.min_length = 0.1;
        props.max_length = 2.5;
        props.lifetime = 5.0;
        props.width_scale = number_sequence(&[(0.0, 1.0), (1.0, 1.0)]);
    }
    effects.set_trail_attachments(id, Some(trail_pair(0.0)));
    let _ = trail_frame(&mut effects, id, &textures);
    for frame in 1..=4 {
        effects.set_trail_attachments(id, Some(trail_pair(frame as f32)));
        let visual = trail_frame(&mut effects, id, &textures);
        assert_eq!(visual.segments.len(), 2.min(frame as usize));
        let total: f32 = visual.segments.iter().map(|segment| segment.length).sum();
        assert!(total <= 2.5 + 1e-6);
        assert_close(total, 2.0_f32.min(frame as f32), 1e-6);
    }

    let textures = TextureSet::new();
    let mut effects = Effects::new(0);
    let id = EffectId::new(33);
    effects
        .insert_trail(id, TrailProperties::default())
        .unwrap();
    {
        let props = effects.trail_mut(id).unwrap().properties_mut();
        props.min_length = 0.1;
        props.max_length = 0.0;
        props.lifetime = 0.1;
        props.width_scale = number_sequence(&[(0.0, 1.0), (1.0, 1.0)]);
    }
    effects.set_trail_attachments(id, Some(trail_pair(0.0)));
    let _ = trail_frame(&mut effects, id, &textures);
    for frame in 1..=12 {
        effects.set_trail_attachments(id, Some(trail_pair(frame as f32)));
        let visual = trail_frame(&mut effects, id, &textures);
        if frame >= 7 {
            assert_eq!(visual.segments.len(), 6, "frame {frame}");
        }
    }
}

fn part(id: u64, x: f32, size: f32, mass: f32) -> PartSnapshot {
    let mut part = PartSnapshot::new(id, CFrame::new(x, 0.0, 0.0), Vector3::new(size, 1.0, 1.0));
    part.mass = mass;
    part
}

fn blast_events(
    parts: &[PartSnapshot],
    joints: &[JointSnapshot],
    properties: ExplosionProperties,
) -> Vec<BlastEvent> {
    let mut effects = Effects::new(0);
    let id = EffectId::new(100);
    effects.insert_explosion(id, properties).unwrap();
    let world = BlastWorld::new(parts, joints);
    effects.blast_phase(0.0, &world).events
}

fn v9_properties() -> ExplosionProperties {
    ExplosionProperties {
        blast_pressure: 500_000.0,
        blast_radius: 4.0,
        destroy_joint_radius_percent: 1.0,
        explosion_type: ExplosionType::NoCraters,
        local_transparency_modifier: 0.0,
        position: Vector3::new(0.0, 0.0, 0.0),
        time_scale: 1.0,
        visible: true,
    }
}

#[test]
fn v9_explosion_impulses_and_hit() {
    let parts = [
        part(1, 0.0, 1.0, 1.0),
        part(2, 2.5, 1.0, 1.0),
        part(3, 4.499, 1.0, 1.0),
        part(4, 4.5, 1.0, 1.0),
        part(5, 4.501, 1.0, 1.0),
    ];
    let events = blast_events(&parts, &[], v9_properties());
    let hits: Vec<(u64, f32)> = events
        .iter()
        .filter_map(|event| match event {
            BlastEvent::Hit { part, distance, .. } => Some((*part, *distance)),
            _ => None,
        })
        .collect();
    assert_eq!(
        hits.iter().map(|(part, _)| *part).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    let expected_distances = [0.0_f32, 2.0, 3.999, 4.0];
    for ((_, actual), expected) in hits.iter().zip(expected_distances) {
        assert_close(*actual, expected, 1e-6);
    }
    let impulse = events
        .iter()
        .find_map(|event| match event {
            BlastEvent::Impulse {
                part,
                delta_velocity,
                ..
            } if *part == 2 => Some(*delta_velocity),
            _ => None,
        })
        .expect("impulse for the second part");
    assert_close(impulse.x, 82.236_84, 1e-5);
    assert_close(impulse.y, 0.0, 1e-6);

    let heavy = [part(1, 2.5, 1.0, 10.0), part(2, 2.5, 1.0, 1.0)];
    let events = blast_events(&heavy, &[], v9_properties());
    let impulses: Vec<f32> = events
        .iter()
        .filter_map(|event| match event {
            BlastEvent::Impulse { delta_velocity, .. } => Some(delta_velocity.x),
            _ => None,
        })
        .collect();
    assert_close(impulses[0], 8.223_684, 1e-5);
    assert_close(impulses[1], 82.236_84, 1e-5);

    let mut low = v9_properties();
    low.blast_pressure = 100_000.0;
    let events = blast_events(&[part(1, 2.5, 1.0, 1.0)], &[], low);
    let impulse = events
        .iter()
        .find_map(|event| match event {
            BlastEvent::Impulse { delta_velocity, .. } => Some(*delta_velocity),
            _ => None,
        })
        .unwrap();
    assert_close(impulse.x, 16.447_368, 1e-5);

    let mut none = v9_properties();
    none.blast_pressure = 0.0;
    let events = blast_events(&[part(1, 2.5, 1.0, 1.0)], &[], none);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BlastEvent::Hit { .. }))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BlastEvent::Impulse { .. }))
    );

    let mut anchored =
        PartSnapshot::new(1, CFrame::new(2.5, 0.0, 0.0), Vector3::new(1.0, 1.0, 1.0));
    anchored.anchored = true;
    let events = blast_events(&[anchored], &[], v9_properties());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BlastEvent::Hit { .. }))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BlastEvent::Impulse { .. }))
    );

    let direction_properties = v9_properties();
    let events = blast_events(
        &[
            part(1, 3.0, 0.0, 1.0),
            PartSnapshot::new(2, CFrame::new(0.0, 2.0, 0.0), Vector3::new(0.0, 0.0, 0.0)),
        ],
        &[],
        direction_properties,
    );
    let impulses: Vec<Vector3> = events
        .iter()
        .filter_map(|event| match event {
            BlastEvent::Impulse { delta_velocity, .. } => Some(*delta_velocity),
            _ => None,
        })
        .collect();
    assert_close(impulses[0].x, 82.236_84, 1e-5);
    assert_close(impulses[0].y, 0.0, 1e-6);
    assert_close(impulses[1].x, 0.0, 1e-6);
    assert_close(impulses[1].y, 82.236_84, 1e-5);

    let mut coincident =
        PartSnapshot::new(1, CFrame::new(0.0, 0.0, 0.0), Vector3::new(0.0, 0.0, 0.0));
    coincident.mass = 1.0;
    let events = blast_events(&[coincident], &[], v9_properties());
    let impulse = events
        .iter()
        .find_map(|event| match event {
            BlastEvent::Impulse { delta_velocity, .. } => Some(*delta_velocity),
            _ => None,
        })
        .unwrap();
    assert_close(impulse.x, 0.0, 1e-6);
    assert_close(impulse.y, 82.236_84, 1e-5);

    let mut partial = PartSnapshot::new(1, CFrame::new(4.0, 0.0, 0.0), Vector3::new(2.0, 1.0, 1.0));
    partial.mass = 1.0;
    let mut outside = PartSnapshot::new(2, CFrame::new(5.5, 0.0, 0.0), Vector3::new(1.0, 1.0, 1.0));
    outside.mass = 1.0;
    let events = blast_events(&[partial, outside], &[], v9_properties());
    let hits: Vec<(u64, f32)> = events
        .iter()
        .filter_map(|event| match event {
            BlastEvent::Hit { part, distance, .. } => Some((*part, *distance)),
            _ => None,
        })
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0, 1);
    assert_close(hits[0].1, 3.0, 1e-6);
}

#[test]
fn v9_joint_breaking() {
    let joints = [
        JointSnapshot::new(1, JointKind::JointInstance, Vector3::new(1.5, 0.0, 0.0)),
        JointSnapshot::new(2, JointKind::WeldConstraint, Vector3::new(2.5, 0.0, 0.0)),
        JointSnapshot::new(3, JointKind::JointInstance, Vector3::new(3.5, 0.0, 0.0)),
    ];
    for (fraction, expected) in [(1.0, vec![1, 2, 3]), (0.5, vec![1]), (0.0, Vec::new())] {
        let mut properties = v9_properties();
        properties.destroy_joint_radius_percent = fraction;
        let events = blast_events(&[], &joints, properties);
        let broken: Vec<u64> = events
            .iter()
            .filter_map(|event| match event {
                BlastEvent::JointBroken { joint, .. } => Some(*joint),
                _ => None,
            })
            .collect();
        assert_eq!(broken, expected, "fraction {fraction}");
    }
}

#[test]
fn v10_cleanup_timer() {
    for (radius, expected) in [(0.0, 3.0), (0.5, 3.0), (1.0, 2.0), (4.0, 2.75), (10.0, 2.9)] {
        let mut properties = v9_properties();
        properties.blast_radius = radius;
        let mut effects = Effects::new(0);
        let id = EffectId::new(1);
        effects.insert_explosion(id, properties).unwrap();
        assert_close(
            effects.explosion(id).unwrap().cleanup_delay(),
            expected,
            1e-6,
        );
        let world = BlastWorld::empty();
        effects.blast_phase(0.0, &world);
        assert_close(
            effects.explosion(id).unwrap().cleanup_delay(),
            expected,
            1e-6,
        );
    }

    let mut properties = v9_properties();
    properties.time_scale = 0.5;
    let mut effects = Effects::new(0);
    let id = EffectId::new(2);
    effects.insert_explosion(id, properties).unwrap();
    let world = BlastWorld::empty();
    let mut frames = 0;
    let mut unparented = false;
    for _ in 0..1000 {
        frames += 1;
        let batch = effects.blast_phase(DT, &world);
        if batch
            .events
            .iter()
            .any(|event| matches!(event, BlastEvent::Unparent { .. }))
        {
            unparented = true;
            break;
        }
    }
    assert!(unparented);
    assert_eq!(frames, 330);
    assert!(effects.explosion(id).unwrap().unparented());

    let mut frozen = v9_properties();
    frozen.time_scale = 0.0;
    let mut effects = Effects::new(0);
    let id = EffectId::new(3);
    effects.insert_explosion(id, frozen).unwrap();
    for _ in 0..1000 {
        let batch = effects.blast_phase(DT, &world);
        assert!(
            !batch
                .events
                .iter()
                .any(|event| matches!(event, BlastEvent::Unparent { .. }))
        );
    }

    let mut changing = v9_properties();
    changing.blast_radius = 4.0;
    changing.time_scale = 0.5;
    let mut effects = Effects::new(0);
    let id = EffectId::new(4);
    effects.insert_explosion(id, changing).unwrap();
    let mut frames = 0;
    let mut unparented_at = None;
    for _ in 0..2000 {
        frames += 1;
        if frames == 120 {
            effects
                .explosion_mut(id)
                .unwrap()
                .properties_mut()
                .time_scale = 1.0;
        }
        let batch = effects.blast_phase(DT, &world);
        if batch
            .events
            .iter()
            .any(|event| matches!(event, BlastEvent::Unparent { .. }))
        {
            unparented_at = Some(frames);
            break;
        }
    }
    // 2 s of wall time at half speed gives 1 s of effect time; the remaining
    // 1.75 s then runs at full speed.
    assert_eq!(unparented_at, Some(225));
}

#[test]
fn v11_sequence_envelope_draw() {
    let (mut effects, id, textures) = setup_emitter("Workspace.P.Att.ParticleEmitter");
    {
        let emitter = effects.emitter_mut(id).unwrap();
        assert_eq!(emitter.seed(), 0x71f1_e879_0d8f_013f);
        let props = emitter.properties_mut();
        props.rate = 0.0;
        props.lifetime = range(1.0, 2.0);
        props.speed = range(0.0, 10.0);
        props.size = NumberSequence::from_keypoints(vec![
            NumberSequenceKeypoint::new_with_envelope(0.0, 1.0, 0.5).unwrap(),
            NumberSequenceKeypoint::new(1.0, 3.0),
        ])
        .unwrap();
    }
    effects.emit(id, 1);
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 1);
    let scene = scene_input(&textures);
    let output = effects.step(0.0, &scene);
    let particle = particle_of(&output, id);
    assert_close(particle.lifetime, 1.102_850_615, 1e-6);
    assert_close(particle.size.x, 1.353_442_509, 1e-6);
    assert_close(particle.size.y, 1.353_442_509, 1e-6);
    assert_close(particle.velocity.y, 1.555_764_958, 1e-6);

    let output = effects.step(f64::from(particle.lifetime) * 0.5, &scene);
    let middle = particle_of(&output, id);
    assert_close(middle.age_fraction, 0.5, 1e-6);
    assert_close(middle.size.x, 2.176_721_254, 1e-6);

    let expected = [
        0.102_850_615,
        0.155_576_496,
        0.214_897_387,
        0.512_820_908,
        0.753_512_588,
        0.923_600_519,
        0.853_442_509,
        0.521_717_884,
        0.062_197_970,
        0.345_684_050,
        0.761_130_202,
        0.389_982_178,
    ];
    let mut stream = rbx_effects::SplitMix64::new(0x71f1_e879_0d8f_013f);
    for value in expected {
        assert_close(stream.uniform() as f32, value, 1e-9);
    }

    let sample = |fraction: f32| {
        rbx_effects::sample_number(
            &NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new_with_envelope(0.0, 1.0, 0.5).unwrap(),
                NumberSequenceKeypoint::new(1.0, 3.0),
            ])
            .unwrap(),
            &[0.353_442_509],
            fraction,
        )
    };
    assert_close(sample(0.0), 1.353_442_509, 1e-6);
    assert_close(sample(0.5), 2.176_721_254, 1e-6);
    assert_close(sample(1.0), 3.0, 1e-6);
}

#[test]
fn v12_visual_phase_timescale_and_trail_cadence() {
    let (mut effects, id, textures) = setup_emitter("Workspace.V12");
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 12.0;
        props.lifetime = range(10.0, 10.0);
        props.speed = range(0.0, 0.0);
        props.time_scale = 0.5;
    }
    let scene = scene_input(&textures);
    for _ in 0..60 {
        effects.step(DT, &scene);
    }
    assert_eq!(effects.emitter(id).unwrap().active_particle_count(), 6);

    let (mut effects, id, textures) = setup_emitter("Workspace.V12b");
    effects.emitter_mut(id).unwrap().properties_mut().time_scale = 0.0;
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    for _ in 0..120 {
        effects.step(DT, &scene);
    }
    let output = effects.step(0.0, &scene);
    let particle = particle_of(&output, id);
    assert_eq!(particle.age, 0.0);

    let textures = TextureSet::new();
    let mut effects = Effects::new(0);
    let id = EffectId::new(40);
    effects
        .insert_trail(id, TrailProperties::default())
        .unwrap();
    {
        let props = effects.trail_mut(id).unwrap().properties_mut();
        props.min_length = 0.1;
        props.lifetime = 5.0;
    }
    effects.set_trail_attachments(id, Some(trail_pair(0.0)));
    let scene = scene_input(&textures);
    let _ = effects.step(1.0 / 30.0, &scene);
    effects.set_trail_attachments(id, Some(trail_pair(1.0)));
    let first = effects.step(1.0 / 30.0, &scene);
    let frame = first.trails().next().unwrap();
    assert_eq!(frame.visual.segments.len(), 1);
    assert_close(frame.visual.segments[0].length, 1.0, 1e-6);
    effects.set_trail_attachments(id, Some(trail_pair(2.0)));
    let second = effects.step(1.0 / 30.0, &scene);
    let frame = second.trails().next().unwrap();
    assert_eq!(frame.visual.segments.len(), 2);
    for segment in &frame.visual.segments {
        assert_close(segment.length, 1.0, 1e-6);
    }
}

#[test]
fn velocity_inheritance_and_locked_to_part() {
    let textures = TextureSet::new();
    let scene = scene_input(&textures);
    let mut effects = Effects::new(0);
    let id = EffectId::new(50);
    effects.insert_emitter(id, "Workspace.Inherit").unwrap();
    {
        let emitter = effects.emitter_mut(id).unwrap();
        emitter.set_anchor(
            EmitterAnchor::part(CFrame::new(0.0, 0.0, 0.0), Vector3::new(1.0, 1.0, 1.0))
                .with_parent_velocity(Vector3::new(10.0, 0.0, 0.0)),
        );
        let props = emitter.properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.velocity_inheritance = 0.5;
        props.shape = rbx_effects::ParticleEmitterShape::Box;
        props.shape_style = rbx_effects::ParticleEmitterShapeStyle::Volume;
    }
    effects.emit(id, 1);
    let output = effects.step(0.0, &scene);
    let particle = particle_of(&output, id);
    assert_close(particle.velocity.x, 5.0, 1e-6);

    let mut effects = Effects::new(0);
    let id = EffectId::new(51);
    effects.insert_emitter(id, "Workspace.Locked").unwrap();
    {
        let emitter = effects.emitter_mut(id).unwrap();
        emitter.set_anchor(attachment(0.0, 0.0, 0.0));
        let props = emitter.properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.locked_to_part = true;
    }
    effects.emit(id, 1);
    let output = effects.step(0.0, &scene);
    assert_vector(particle_of(&output, id).position, zero(), 1e-6);
    effects.set_emitter_anchor(id, attachment(0.0, 0.0, 1.0));
    let output = effects.step(DT, &scene);
    let particle = particle_of(&output, id);
    assert_vector(particle.position, Vector3::new(0.0, 0.0, 1.0), 1e-6);
}

#[test]
fn flipbook_loop_selects_the_expected_frame() {
    let mut effects = Effects::new(0);
    let id = EffectId::new(60);
    effects.insert_emitter(id, "Workspace.Flip").unwrap();
    effects.set_emitter_anchor(id, attachment(0.0, 0.0, 0.0));
    let mut textures = TextureSet::new();
    textures.insert(
        "test/flip",
        rbx_effects::Texture::from_rgba8(4, 4, vec![255; 64]).unwrap(),
    );
    {
        let props = effects.emitter_mut(id).unwrap().properties_mut();
        props.rate = 0.0;
        props.speed = range(0.0, 0.0);
        props.lifetime = range(10.0, 10.0);
        props.set_texture_content("test/flip");
        props.flipbook_layout = rbx_effects::ParticleFlipbookLayout::Grid2x2;
        props.flipbook_mode = rbx_effects::ParticleFlipbookMode::Loop;
        props.flipbook_framerate = range(4.0, 4.0);
    }
    effects.emit(id, 1);
    let scene = scene_input(&textures);
    let output = effects.step(0.3, &scene);
    let particle = particle_of(&output, id);
    assert_eq!(particle.frame.frame, 1);
    assert_eq!(particle.frame.next_frame, 2);
    assert_close(particle.frame.blend, 0.2, 1e-6);
    assert_close(particle.frame.uv.u0, 0.5, 1e-6);
    assert_close(particle.frame.uv.v0, 0.0, 1e-6);
    assert_close(particle.frame.uv.u1, 1.0, 1e-6);
    assert_close(particle.frame.uv.v1, 0.5, 1e-6);
}

#[test]
fn legacy_profiles_emit_with_their_procedural_textures() {
    let textures = TextureSet::new();
    let scene = scene_input(&textures);
    let mut effects = Effects::new(0);
    let fire_id = EffectId::new(70);
    let smoke_id = EffectId::new(71);
    let sparkles_id = EffectId::new(72);
    effects.insert_fire(fire_id, "Workspace.Fire").unwrap();
    effects.insert_smoke(smoke_id, "Workspace.Smoke").unwrap();
    effects
        .insert_sparkles(sparkles_id, "Workspace.Sparkles")
        .unwrap();
    for id in [fire_id, smoke_id, sparkles_id] {
        effects.set_legacy_anchor(
            id,
            EmitterAnchor::part(CFrame::new(0.0, 0.0, 0.0), Vector3::new(2.0, 2.0, 2.0)),
        );
    }
    let output = effects.step(1.0, &scene);
    let frames: Vec<_> = output.legacy().collect();
    assert_eq!(frames.len(), 3);
    let fire = frames.iter().find(|frame| frame.id == fire_id).unwrap();
    assert_eq!(fire.visual.kind, rbx_effects::LegacyKind::Fire);
    assert_eq!(
        fire.visual.texture,
        textures.builtin(rbx_effects::BuiltinTexture::Flame)
    );
    assert_eq!(fire.visual.particles.len(), 36);
    let smoke = frames.iter().find(|frame| frame.id == smoke_id).unwrap();
    assert_eq!(
        smoke.visual.texture,
        textures.builtin(rbx_effects::BuiltinTexture::Smoke)
    );
    assert_eq!(smoke.visual.particles.len(), 10);
    for particle in &smoke.visual.particles {
        assert!(particle.transparency < 1.0);
    }
    let sparkles = frames.iter().find(|frame| frame.id == sparkles_id).unwrap();
    assert_eq!(
        sparkles.visual.texture,
        textures.builtin(rbx_effects::BuiltinTexture::Sparkle)
    );
    assert_eq!(sparkles.visual.particles.len(), 25);
    for particle in &sparkles.visual.particles {
        assert_eq!(
            particle.orientation,
            rbx_effects::ParticleOrientation::FacingCamera
        );
        assert!(particle.size.x >= 0.15 && particle.size.x <= 0.35);
    }
}
