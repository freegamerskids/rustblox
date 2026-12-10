//! Acceptance vectors from `docs/spec/tween-animation.md` section 11.

use rbx_anim::{
    AnimationPriority, Animator, ChannelSpec, EasingDirection, EasingStyle, EnumItem, Keyframe,
    KeyframeSequence, Motor6D, Optional, PlaybackState, Pose, PoseEasingDirection, PoseEasingStyle,
    PropertyKind, PropertyStore, PropertyValue, Rig, RigPart, TargetId, TrackId, TweenId,
    TweenInfo, TweenInfoArgs, TweenService, TweenValue, get_value,
};
use rbx_math::{
    CFrame, Color3, ColorSequence, NumberSequence, Rect, UDim, UDim2, Vector2, Vector2int16,
    Vector3,
};
use std::f32::consts::FRAC_1_SQRT_2;

const EPS: f32 = 1e-5;
const TIME_EPS: f32 = 1e-6;

#[track_caller]
fn close_to(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= EPS,
        "expected {expected}, got {actual}"
    );
}

#[track_caller]
fn close_time(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= TIME_EPS,
        "expected {expected}, got {actual}"
    );
}

#[track_caller]
fn assert_matrix(cframe: CFrame, expected: [f32; 9]) {
    let components = cframe.get_components();
    let actual = [
        components[3],
        components[4],
        components[5],
        components[6],
        components[7],
        components[8],
        components[9],
        components[10],
        components[11],
    ];
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() <= EPS,
            "matrix entry {index}: expected {expected}, got {actual}"
        );
    }
}

fn yaw(degrees: f32) -> CFrame {
    CFrame::angles(0.0, degrees.to_radians(), 0.0)
}

fn position(cframe: CFrame) -> Vector3 {
    cframe.position()
}

fn number_value(store: &PropertyStore, target: TargetId) -> f32 {
    match store.get(target, "Value") {
        Some(PropertyValue::Number(value)) => *value,
        other => panic!("expected a number property, got {other:?}"),
    }
}

fn number_tween(
    start: f32,
    goal: f32,
    info: TweenInfo,
) -> (TweenService, PropertyStore, TargetId, TweenId) {
    let target = TargetId(1);
    let mut store = PropertyStore::new();
    store.set(target, "Value", PropertyValue::Number(start));
    let mut service = TweenService::new();
    let spec =
        ChannelSpec::new("Value", PropertyKind::Number, PropertyValue::Number(goal)).unwrap();
    let id = service.create(target, info, vec![spec]);
    (service, store, target, id)
}

fn animation_rig() -> Rig {
    Rig::new(
        vec![
            RigPart::new("Torso", CFrame::IDENTITY),
            RigPart::new("RightArm", CFrame::IDENTITY),
        ],
        vec![Motor6D::new(
            "Torso",
            "RightArm",
            CFrame::IDENTITY,
            CFrame::IDENTITY,
        )],
    )
}

fn static_pose_sequence(pose: Pose) -> KeyframeSequence {
    let mut sequence = KeyframeSequence::new();
    let mut first = Keyframe::unnamed(0.0);
    first.add_pose(pose.clone());
    let mut last = Keyframe::unnamed(2.0);
    last.add_pose(pose);
    sequence.add_keyframe(first);
    sequence.add_keyframe(last);
    sequence
}

fn joint_rotation(step: &rbx_anim::AnimationStep) -> f32 {
    let transform = step.transforms["RightArm"];
    let rotation = transform.rotation();
    let reference = rotation.angle_between(CFrame::IDENTITY);
    if reference < EPS {
        return 0.0;
    }
    // Signed yaw: rotate +Z and read the angle in the XZ plane.
    let z = rotation * Vector3::Z_AXIS;
    z.x.atan2(z.z).to_degrees()
}

// V1. TweenInfo defaults and construction.

#[test]
fn v1_tween_info() {
    let info = TweenInfo::new();
    close_to(info.time(), 1.0);
    assert_eq!(info.easing_style(), EasingStyle::Quad);
    assert_eq!(info.easing_direction(), EasingDirection::Out);
    assert_eq!(info.repeat_count(), 0);
    assert!(!info.reverses());
    close_to(info.delay_time(), 0.0);

    let info = TweenInfo::from_args(TweenInfoArgs {
        time: Optional::Value(2.0),
        ..TweenInfoArgs::default()
    })
    .unwrap();
    close_to(info.time(), 2.0);
    assert_eq!(info.easing_style(), EasingStyle::Quad);

    let info = TweenInfo::from_parts(
        2.0,
        EasingStyle::Linear,
        EasingDirection::In,
        3.0,
        true,
        0.5,
    )
    .unwrap();
    close_to(info.time(), 2.0);
    assert_eq!(info.easing_style(), EasingStyle::Linear);
    assert_eq!(info.easing_direction(), EasingDirection::In);
    assert_eq!(info.repeat_count(), 3);
    assert!(info.reverses());
    close_to(info.delay_time(), 0.5);

    let nil = TweenInfo::from_args(TweenInfoArgs {
        time: Optional::Nil,
        ..TweenInfoArgs::default()
    });
    assert!(nil.is_err());

    for style in [EasingStyle::Bezier, EasingStyle::Spring] {
        let rejected = TweenInfo::from_parts(1.0, style, EasingDirection::Out, 0.0, false, 0.0);
        assert!(rejected.is_err());
    }

    let indefinite = TweenInfo::from_parts(
        1.0,
        EasingStyle::Linear,
        EasingDirection::Out,
        -1.0,
        false,
        0.0,
    )
    .unwrap();
    assert!(indefinite.is_indefinite());

    close_to(
        get_value(0.5, EasingStyle::Quad, EasingDirection::Out).unwrap(),
        0.75,
    );
}

// V2. Easing values for every style and direction.

const V2_TABLE: &[(EasingStyle, EasingDirection, [f32; 5])] = &[
    (
        EasingStyle::Linear,
        EasingDirection::In,
        [0.0, 0.25, 0.5, 0.75, 1.0],
    ),
    (
        EasingStyle::Linear,
        EasingDirection::Out,
        [0.0, 0.25, 0.5, 0.75, 1.0],
    ),
    (
        EasingStyle::Linear,
        EasingDirection::InOut,
        [0.0, 0.25, 0.5, 0.75, 1.0],
    ),
    (
        EasingStyle::Sine,
        EasingDirection::In,
        [0.0, 0.076120, 0.292893, 0.617317, 1.0],
    ),
    (
        EasingStyle::Sine,
        EasingDirection::Out,
        [0.0, 0.382683, FRAC_1_SQRT_2, 0.923880, 1.0],
    ),
    (
        EasingStyle::Sine,
        EasingDirection::InOut,
        [0.0, 0.146447, 0.5, 0.853553, 1.0],
    ),
    (
        EasingStyle::Quad,
        EasingDirection::In,
        [0.0, 0.0625, 0.25, 0.5625, 1.0],
    ),
    (
        EasingStyle::Quad,
        EasingDirection::Out,
        [0.0, 0.4375, 0.75, 0.9375, 1.0],
    ),
    (
        EasingStyle::Quad,
        EasingDirection::InOut,
        [0.0, 0.125, 0.5, 0.875, 1.0],
    ),
    (
        EasingStyle::Cubic,
        EasingDirection::In,
        [0.0, 0.015625, 0.125, 0.421875, 1.0],
    ),
    (
        EasingStyle::Cubic,
        EasingDirection::Out,
        [0.0, 0.578125, 0.875, 0.984375, 1.0],
    ),
    (
        EasingStyle::Cubic,
        EasingDirection::InOut,
        [0.0, 0.0625, 0.5, 0.9375, 1.0],
    ),
    (
        EasingStyle::Quart,
        EasingDirection::In,
        [0.0, 0.003906, 0.0625, 0.316406, 1.0],
    ),
    (
        EasingStyle::Quart,
        EasingDirection::Out,
        [0.0, 0.683594, 0.9375, 0.996094, 1.0],
    ),
    (
        EasingStyle::Quart,
        EasingDirection::InOut,
        [0.0, 0.03125, 0.5, 0.96875, 1.0],
    ),
    (
        EasingStyle::Quint,
        EasingDirection::In,
        [0.0, 0.000977, 0.03125, 0.237305, 1.0],
    ),
    (
        EasingStyle::Quint,
        EasingDirection::Out,
        [0.0, 0.762695, 0.96875, 0.999023, 1.0],
    ),
    (
        EasingStyle::Quint,
        EasingDirection::InOut,
        [0.0, 0.015625, 0.5, 0.984375, 1.0],
    ),
    (
        EasingStyle::Exponential,
        EasingDirection::In,
        [0.0, 0.005524, 0.031250, 0.176777, 1.0],
    ),
    (
        EasingStyle::Exponential,
        EasingDirection::Out,
        [0.0, 0.823223, 0.968750, 0.994476, 1.0],
    ),
    (
        EasingStyle::Exponential,
        EasingDirection::InOut,
        [0.0, 0.015625, 0.5, 0.984375, 1.0],
    ),
    (
        EasingStyle::Circular,
        EasingDirection::In,
        [0.0, 0.031754, 0.133975, 0.338562, 1.0],
    ),
    (
        EasingStyle::Circular,
        EasingDirection::Out,
        [0.0, 0.661438, 0.866025, 0.968246, 1.0],
    ),
    (
        EasingStyle::Circular,
        EasingDirection::InOut,
        [0.0, 0.066987, 0.5, 0.933013, 1.0],
    ),
    (
        EasingStyle::Back,
        EasingDirection::In,
        [0.0, -0.064137, -0.087698, 0.182590, 1.0],
    ),
    (
        EasingStyle::Back,
        EasingDirection::Out,
        [0.0, 0.817410, 1.087697, 1.064137, 1.0],
    ),
    (
        EasingStyle::Back,
        EasingDirection::InOut,
        [0.0, -0.043849, 0.5, 1.043849, 1.0],
    ),
    (
        EasingStyle::Bounce,
        EasingDirection::In,
        [0.0, 0.027344, 0.234375, 0.527344, 1.0],
    ),
    (
        EasingStyle::Bounce,
        EasingDirection::Out,
        [0.0, 0.472656, 0.765625, 0.972656, 1.0],
    ),
    (
        EasingStyle::Bounce,
        EasingDirection::InOut,
        [0.0, 0.117188, 0.5, 0.882812, 1.0],
    ),
    (
        EasingStyle::Elastic,
        EasingDirection::In,
        [0.0, -0.005104, -0.022097, 0.067650, 1.0],
    ),
    (
        EasingStyle::Elastic,
        EasingDirection::Out,
        [0.0, 0.932350, 1.022097, 1.005104, 1.0],
    ),
    (
        EasingStyle::Elastic,
        EasingDirection::InOut,
        [0.0, -0.011049, 0.5, 1.011049, 1.0],
    ),
];

#[test]
fn v2_easing_table() {
    let alphas = [0.0, 0.25, 0.5, 0.75, 1.0];
    for (style, direction, expected) in V2_TABLE {
        for (alpha, expected) in alphas.iter().zip(expected) {
            let value = get_value(*alpha, *style, *direction).unwrap();
            assert!(
                (value - expected).abs() <= 1e-5,
                "{style:?} {direction:?} at {alpha}: expected {expected}, got {value}"
            );
        }
    }
}

// V3. GetValue clamping and errors.

#[test]
fn v3_get_value_clamping_and_errors() {
    let out = EasingDirection::Out;
    for (alpha, expected) in [
        (-0.5, 0.0),
        (0.0, 0.0),
        (0.25, 0.4375),
        (0.5, 0.75),
        (0.75, 0.9375),
        (1.25, 1.0),
    ] {
        close_to(get_value(alpha, EasingStyle::Quad, out).unwrap(), expected);
    }
    for direction in [
        EasingDirection::In,
        EasingDirection::Out,
        EasingDirection::InOut,
    ] {
        close_to(get_value(0.5, EasingStyle::Linear, direction).unwrap(), 0.5);
    }
    assert!(get_value(0.5, EasingStyle::Bezier, out).is_err());
    assert!(get_value(0.5, EasingStyle::Spring, out).is_err());

    let info = TweenInfo::from_parts(1.0, EasingStyle::Quad, out, 0.0, false, 0.0).unwrap();
    close_to(info.get_value(0.5).unwrap(), 0.75);
    let info = TweenInfo::from_parts(
        1.0,
        EasingStyle::Linear,
        EasingDirection::In,
        7.0,
        true,
        3.0,
    )
    .unwrap();
    close_to(info.get_value(0.5).unwrap(), 0.5);
}

// V4. Number tween over time.

#[test]
fn v4_number_tween_over_time() {
    let info = TweenInfo::from_parts(
        2.0,
        EasingStyle::Quad,
        EasingDirection::Out,
        0.0,
        false,
        0.0,
    )
    .unwrap();
    let (mut service, mut store, target, id) = number_tween(0.0, 100.0, info);
    assert!(service.play(id, &mut store).unwrap().is_empty());
    assert_eq!(service.playback_state(id), Some(PlaybackState::Playing));
    close_to(number_value(&store, target), 0.0);

    for (delta, leg, eased, expected) in [
        (0.5, 0.25, 0.4375, 43.75),
        (0.5, 0.5, 0.75, 75.0),
        (0.5, 0.75, 0.9375, 93.75),
    ] {
        let _ = leg;
        let _ = eased;
        service.advance(delta, &mut store);
        close_to(number_value(&store, target), expected);
    }
    let mut events = Vec::new();
    events.extend(service.advance(0.5, &mut store).events);
    close_to(number_value(&store, target), 100.0);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].state, PlaybackState::Completed);
    assert_eq!(service.playback_state(id), Some(PlaybackState::Completed));
    // Further updates do nothing.
    assert!(service.advance(0.5, &mut store).events.is_empty());
    assert!(service.advance(0.5, &mut store).writes.is_empty());
}

// V5. Delay and pause.

#[test]
fn v5_delay_and_pause() {
    let info = TweenInfo::from_parts(
        1.0,
        EasingStyle::Linear,
        EasingDirection::In,
        0.0,
        false,
        0.5,
    )
    .unwrap();
    let (mut service, mut store, target, id) = number_tween(0.0, 100.0, info);
    service.play(id, &mut store).unwrap();
    assert_eq!(service.playback_state(id), Some(PlaybackState::Delayed));
    close_to(number_value(&store, target), 0.0);

    service.advance(0.25, &mut store);
    assert_eq!(service.playback_state(id), Some(PlaybackState::Delayed));
    close_to(number_value(&store, target), 0.0);

    service.advance(0.25, &mut store);
    assert_eq!(service.playback_state(id), Some(PlaybackState::Playing));
    close_to(number_value(&store, target), 0.0);

    service.advance(0.25, &mut store);
    close_to(number_value(&store, target), 25.0);

    service.pause(id).unwrap();
    assert_eq!(service.playback_state(id), Some(PlaybackState::Paused));
    let frozen = service.advance(1.25, &mut store);
    assert!(frozen.events.is_empty());
    assert!(frozen.writes.is_empty());
    close_to(number_value(&store, target), 25.0);

    service.play(id, &mut store).unwrap();
    assert_eq!(service.playback_state(id), Some(PlaybackState::Playing));
    service.advance(0.25, &mut store);
    close_to(number_value(&store, target), 50.0);
    let done = service.advance(0.5, &mut store);
    close_to(number_value(&store, target), 100.0);
    assert_eq!(done.events.len(), 1);
    assert_eq!(done.events[0].state, PlaybackState::Completed);
}

// V6. Repeat, reverse and delay interaction.

fn assert_linear_sequence(repeat: f32, reverses: bool, steps: &[(f32, f32)]) {
    let info = TweenInfo::from_parts(
        1.0,
        EasingStyle::Linear,
        EasingDirection::In,
        repeat.into(),
        reverses,
        0.0,
    )
    .unwrap();
    let (mut service, mut store, target, id) = number_tween(0.0, 10.0, info);
    service.play(id, &mut store).unwrap();
    close_to(number_value(&store, target), 0.0);
    for (delta, expected) in steps {
        service.advance(*delta, &mut store);
        close_to(number_value(&store, target), *expected);
    }
}

#[test]
fn v6_repeat_and_reverse() {
    assert_linear_sequence(
        1.0,
        false,
        &[(0.5, 5.0), (0.5, 10.0), (0.25, 2.5), (0.75, 10.0)],
    );
    assert_linear_sequence(
        0.0,
        true,
        &[(0.5, 5.0), (0.5, 10.0), (0.5, 5.0), (0.5, 0.0)],
    );
    assert_linear_sequence(
        1.0,
        true,
        &[
            (0.5, 5.0),
            (0.5, 10.0),
            (0.5, 5.0),
            (0.5, 0.0),
            (0.5, 5.0),
            (0.5, 10.0),
            (0.5, 5.0),
            (0.5, 0.0),
        ],
    );
}

// V7. Overlapping tweens on one property.

#[test]
fn v7_overlapping_tweens() {
    let linear = TweenInfo::from_parts(
        1.0,
        EasingStyle::Linear,
        EasingDirection::In,
        0.0,
        false,
        0.0,
    )
    .unwrap();
    let target = TargetId(1);
    let mut store = PropertyStore::new();
    store.set(target, "Value", PropertyValue::Number(0.0));
    let mut service = TweenService::new();
    let first = service.create(
        target,
        linear,
        vec![
            ChannelSpec::new("Value", PropertyKind::Number, PropertyValue::Number(100.0)).unwrap(),
        ],
    );
    let second = service.create(
        target,
        linear,
        vec![ChannelSpec::new("Value", PropertyKind::Number, PropertyValue::Number(0.0)).unwrap()],
    );
    service.play(first, &mut store).unwrap();
    service.advance(0.5, &mut store);
    close_to(number_value(&store, target), 50.0);

    let events = service.play(second, &mut store).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].tween, first);
    assert_eq!(events[0].state, PlaybackState::Cancelled);
    assert_eq!(
        service.playback_state(first),
        Some(PlaybackState::Cancelled)
    );
    assert_eq!(service.playback_state(second), Some(PlaybackState::Playing));

    service.advance(0.5, &mut store);
    close_to(number_value(&store, target), 25.0);
    let done = service.advance(0.5, &mut store);
    close_to(number_value(&store, target), 0.0);
    assert_eq!(done.events.len(), 1);
    assert_eq!(done.events[0].tween, second);
    assert_eq!(done.events[0].state, PlaybackState::Completed);
}

// V8. Property type interpolation.

#[test]
fn v8_type_interpolation() {
    let rows: Vec<(TweenValue, TweenValue, f32, f32, TweenValue)> = vec![
        (
            TweenValue::Number(0.0),
            TweenValue::Number(100.0),
            0.25,
            0.25,
            TweenValue::Number(25.0),
        ),
        (
            TweenValue::Vector2(Vector2::new(2.0, 4.0)),
            TweenValue::Vector2(Vector2::new(6.0, 0.0)),
            0.25,
            0.25,
            TweenValue::Vector2(Vector2::new(3.0, 3.0)),
        ),
        (
            TweenValue::Vector3(Vector3::new(1.0, 2.0, 3.0)),
            TweenValue::Vector3(Vector3::new(5.0, 4.0, 1.0)),
            0.5,
            0.5,
            TweenValue::Vector3(Vector3::new(3.0, 3.0, 2.0)),
        ),
        (
            TweenValue::Vector2int16(Vector2int16::new(0, 0)),
            TweenValue::Vector2int16(Vector2int16::new(100, 51)),
            0.5,
            0.5,
            TweenValue::Vector2int16(Vector2int16::new(50, 25)),
        ),
        (
            TweenValue::Color3(Color3::new(0.2, 0.4, 0.6)),
            TweenValue::Color3(Color3::new(1.0, 0.8, 0.2)),
            0.5,
            0.5,
            TweenValue::Color3(Color3::new(0.6, 0.6, 0.4)),
        ),
        (
            TweenValue::UDim(UDim::new(0.0, 10.0)),
            TweenValue::UDim(UDim::new(1.0, 20.0)),
            0.25,
            0.25,
            TweenValue::UDim(UDim::new(0.25, 12.0)),
        ),
        (
            TweenValue::UDim2(UDim2::from_offset(100.0, 50.0)),
            TweenValue::UDim2(UDim2::from_scale(1.0, 1.0)),
            0.5,
            0.5,
            TweenValue::UDim2(UDim2::new(0.5, 50.0, 0.5, 25.0)),
        ),
        (
            TweenValue::Rect(Rect::new(Vector2::new(0.0, 0.0), Vector2::new(100.0, 50.0))),
            TweenValue::Rect(Rect::new(
                Vector2::new(10.0, 10.0),
                Vector2::new(200.0, 100.0),
            )),
            0.5,
            0.5,
            TweenValue::Rect(Rect::new(Vector2::new(5.0, 5.0), Vector2::new(150.0, 75.0))),
        ),
        (
            TweenValue::CFrame(CFrame::IDENTITY),
            TweenValue::CFrame(CFrame::new(10.0, 0.0, 0.0) * yaw(90.0)),
            0.5,
            0.5,
            TweenValue::CFrame(CFrame::new(5.0, 0.0, 0.0) * yaw(45.0)),
        ),
    ];
    for (start, goal, alpha, eased, expected) in rows {
        let actual = start.lerp(&goal, alpha, eased).unwrap();
        match (&actual, &expected) {
            (TweenValue::Rect(a), TweenValue::Rect(b)) => {
                close_to(a.min().x, b.min().x);
                close_to(a.min().y, b.min().y);
                close_to(a.max().x, b.max().x);
                close_to(a.max().y, b.max().y);
            }
            (TweenValue::CFrame(a), TweenValue::CFrame(b)) => {
                assert!((a.position() - b.position()).magnitude() <= EPS);
                assert!(a.rotation().angle_between(b.rotation()) <= EPS);
            }
            _ => assert_eq!(actual, expected, "row value"),
        }
    }

    let boolean = TweenValue::Boolean(false);
    let true_goal = TweenValue::Boolean(true);
    assert_eq!(
        boolean.lerp(&true_goal, 0.5, 0.9).unwrap(),
        TweenValue::Boolean(false)
    );
    assert_eq!(
        boolean.lerp(&true_goal, 1.0, 1.0).unwrap(),
        TweenValue::Boolean(true)
    );

    let plastic = TweenValue::EnumItem(EnumItem::new("Material", 256));
    let neon = TweenValue::EnumItem(EnumItem::new("Material", 288));
    assert_eq!(
        plastic.lerp(&neon, 0.5, 0.5).unwrap(),
        TweenValue::EnumItem(EnumItem::new("Material", 256))
    );
    assert_eq!(
        plastic.lerp(&neon, 1.0, 1.0).unwrap(),
        TweenValue::EnumItem(EnumItem::new("Material", 288))
    );

    // Non-tweenable property types are rejected even with a matching goal.
    assert_eq!(
        ChannelSpec::new("Value", PropertyKind::Int32, PropertyValue::Int32(10)),
        Err(rbx_anim::TweenError::UnsupportedType(PropertyKind::Int32))
    );
    assert_eq!(
        ChannelSpec::new(
            "Sequence",
            PropertyKind::NumberSequence,
            PropertyValue::NumberSequence(NumberSequence::constant(1.0))
        ),
        Err(rbx_anim::TweenError::UnsupportedType(
            PropertyKind::NumberSequence
        ))
    );
    assert_eq!(
        ChannelSpec::new(
            "Color",
            PropertyKind::ColorSequence,
            PropertyValue::ColorSequence(
                ColorSequence::constant(Color3::new(1.0, 0.0, 0.0)).unwrap()
            )
        ),
        Err(rbx_anim::TweenError::UnsupportedType(
            PropertyKind::ColorSequence
        ))
    );
    // A goal whose type does not match the property is a type mismatch.
    assert_eq!(
        ChannelSpec::new("Value", PropertyKind::Number, PropertyValue::Int32(10)),
        Err(rbx_anim::TweenError::TypeMismatch {
            expected: PropertyKind::Number,
            given: PropertyKind::Int32,
        })
    );
}

// V9. CFrame tween rotation.

#[test]
fn v9_cframe_rotation() {
    let start = CFrame::IDENTITY;
    let goal = CFrame::new(10.0, 0.0, 0.0) * yaw(90.0);
    let half = start.lerp(goal, 0.5);
    assert!((position(half) - Vector3::new(5.0, 0.0, 0.0)).magnitude() <= EPS);
    assert_matrix(
        half,
        [
            FRAC_1_SQRT_2,
            0.0,
            FRAC_1_SQRT_2,
            0.0,
            1.0,
            0.0,
            -FRAC_1_SQRT_2,
            0.0,
            FRAC_1_SQRT_2,
        ],
    );

    let quarter = start.lerp(goal, 0.25);
    assert!((position(quarter) - Vector3::new(2.5, 0.0, 0.0)).magnitude() <= EPS);
    assert!(quarter.rotation().angle_between(yaw(22.5)) <= EPS);

    let short_arc = start.lerp(yaw(270.0), 0.5);
    assert!(short_arc.rotation().angle_between(yaw(-45.0)) <= EPS);
}

// V10. Animation track fade and advancement.

fn length_two_sequence() -> KeyframeSequence {
    let mut sequence = KeyframeSequence::new();
    let mut first = Keyframe::unnamed(0.0);
    first.add_pose(Pose::new("RightArm", CFrame::IDENTITY));
    let mut last = Keyframe::unnamed(2.0);
    last.add_pose(Pose::new("RightArm", CFrame::IDENTITY));
    sequence.add_keyframe(first);
    sequence.add_keyframe(last);
    sequence
}

const FRAME: f32 = 1.0 / 60.0;

#[test]
fn v10_track_fade_and_advancement() {
    let rig = animation_rig();
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &length_two_sequence())
        .unwrap();
    animator.play(track, 0.5, 1.0, 1.0).unwrap();
    {
        let state = animator.track(track).unwrap();
        close_to(state.time_position(), 0.0);
        close_to(state.weight_current(), 0.0);
        close_to(state.weight_target(), 1.0);
        assert!(state.is_playing());
    }
    for _ in 0..15 {
        let _ = animator.advance(FRAME, &rig);
    }
    {
        let state = animator.track(track).unwrap();
        close_time(state.time_position(), 0.25);
        close_to(state.weight_current(), 0.5);
        assert!(state.is_playing());
    }
    for _ in 0..15 {
        let _ = animator.advance(FRAME, &rig);
    }
    {
        let state = animator.track(track).unwrap();
        close_time(state.time_position(), 0.5);
        close_to(state.weight_current(), 1.0);
    }
    let mut events = Vec::new();
    for _ in 0..90 {
        events.extend(animator.advance(FRAME, &rig).events);
    }
    {
        let state = animator.track(track).unwrap();
        close_time(state.time_position(), 2.0);
        close_to(state.weight_current(), 0.0);
        close_to(state.weight_target(), 0.0);
        assert!(!state.is_playing());
    }
    let stopped = events
        .iter()
        .position(|event| matches!(event, rbx_anim::AnimationEvent::Stopped { .. }))
        .unwrap();
    let ended = events
        .iter()
        .position(|event| matches!(event, rbx_anim::AnimationEvent::Ended { .. }))
        .unwrap();
    assert!(stopped < ended);
    assert!(animator.get_playing_animation_tracks().is_empty());

    // Stop at 0.5 s with a one-second fade.
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &length_two_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    for _ in 0..30 {
        let _ = animator.advance(FRAME, &rig);
    }
    let events = animator.stop(track, 1.0).unwrap();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        rbx_anim::AnimationEvent::Stopped { .. }
    ));
    {
        let state = animator.track(track).unwrap();
        assert!(!state.is_playing());
        close_time(state.time_position(), 0.5);
        close_to(state.weight_target(), 0.0);
    }
    for _ in 0..30 {
        let _ = animator.advance(FRAME, &rig);
    }
    close_to(animator.track(track).unwrap().weight_current(), 0.5);
    let mut ended_seen = false;
    for _ in 0..30 {
        ended_seen |= animator
            .advance(FRAME, &rig)
            .events
            .iter()
            .any(|event| matches!(event, rbx_anim::AnimationEvent::Ended { .. }));
    }
    assert!(ended_seen);
    close_to(animator.track(track).unwrap().weight_current(), 0.0);
    assert!(animator.get_playing_animation_tracks().is_empty());

    // AdjustSpeed(2) at 0.5 s.
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &length_two_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    for _ in 0..30 {
        let _ = animator.advance(FRAME, &rig);
    }
    animator.adjust_speed(track, 2.0).unwrap();
    let _ = animator.advance(FRAME, &rig);
    close_time(
        animator.track(track).unwrap().time_position(),
        0.5 + 2.0 * FRAME,
    );
}

// V11. Keyframe interpolation.

fn pose_sequence(first: Pose, second: Pose) -> KeyframeSequence {
    let mut sequence = KeyframeSequence::new();
    let mut first_frame = Keyframe::unnamed(0.0);
    first_frame.add_pose(first);
    let mut second_frame = Keyframe::unnamed(1.0);
    second_frame.add_pose(second);
    sequence.add_keyframe(first_frame);
    sequence.add_keyframe(second_frame);
    sequence
}

fn posed_track(sequence: &KeyframeSequence) -> (Animator, TrackId, Rig) {
    let rig = animation_rig();
    let mut animator = Animator::new();
    let track = animator.load_animation("clip", sequence).unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    (animator, track, rig)
}

#[test]
fn v11_keyframe_interpolation() {
    let sequence = pose_sequence(
        Pose::new("RightArm", CFrame::IDENTITY),
        Pose::new("RightArm", yaw(90.0)),
    );
    let (mut animator, track, rig) = posed_track(&sequence);
    let _ = track;
    for (time, degrees) in [
        (0.0, 0.0),
        (0.25, 22.5),
        (0.5, 45.0),
        (0.75, 67.5),
        (1.0, 90.0),
    ] {
        animator.set_time_position(track, time).unwrap();
        let step = animator.step_animations(0.0, &rig);
        let transform = step.transforms["RightArm"];
        assert!(
            transform.rotation().angle_between(yaw(degrees)) <= EPS,
            "at {time}: expected {degrees} degrees, got {transform:?}"
        );
        assert!((position(transform)).magnitude() <= EPS);
    }
    assert_matrix(
        {
            animator.set_time_position(track, 0.5).unwrap();
            animator.step_animations(0.0, &rig).transforms["RightArm"]
        },
        [
            FRAC_1_SQRT_2,
            0.0,
            FRAC_1_SQRT_2,
            0.0,
            1.0,
            0.0,
            -FRAC_1_SQRT_2,
            0.0,
            FRAC_1_SQRT_2,
        ],
    );
}

// V12. Pose easing.

#[test]
fn v12_pose_easing() {
    for (style, direction, expected_degrees) in [
        (PoseEasingStyle::CubicV2, PoseEasingDirection::Out, 11.25),
        (PoseEasingStyle::CubicV2, PoseEasingDirection::In, 78.75),
        (PoseEasingStyle::Constant, PoseEasingDirection::Out, 0.0),
    ] {
        let sequence = pose_sequence(
            Pose::new("RightArm", CFrame::IDENTITY).with_easing(style, direction),
            Pose::new("RightArm", yaw(90.0)),
        );
        let (mut animator, track, rig) = posed_track(&sequence);
        animator.set_time_position(track, 0.5).unwrap();
        let step = animator.step_animations(0.0, &rig);
        let transform = step.transforms["RightArm"];
        assert!(
            transform.rotation().angle_between(yaw(expected_degrees)) <= EPS,
            "{style:?} {direction:?}: expected {expected_degrees}, got {transform:?}"
        );
    }
    // Constant snaps only at the next keyframe.
    let sequence = pose_sequence(
        Pose::new("RightArm", CFrame::IDENTITY)
            .with_easing(PoseEasingStyle::Constant, PoseEasingDirection::Out),
        Pose::new("RightArm", yaw(90.0)),
    );
    let (mut animator, track, rig) = posed_track(&sequence);
    animator.set_time_position(track, 1.0).unwrap();
    let step = animator.step_animations(0.0, &rig);
    assert!(
        step.transforms["RightArm"]
            .rotation()
            .angle_between(yaw(90.0))
            <= EPS
    );

    // The exact V12 matrices.
    let sequence = pose_sequence(
        Pose::new("RightArm", CFrame::IDENTITY)
            .with_easing(PoseEasingStyle::CubicV2, PoseEasingDirection::Out),
        Pose::new("RightArm", yaw(90.0)),
    );
    let (mut animator, track, rig) = posed_track(&sequence);
    animator.set_time_position(track, 0.5).unwrap();
    let transform = animator.step_animations(0.0, &rig).transforms["RightArm"];
    assert_matrix(
        transform,
        [
            0.980_785_3,
            0.0,
            0.195_090_32,
            0.0,
            1.0,
            0.0,
            -0.195_090_32,
            0.0,
            0.980_785_3,
        ],
    );
}

// V13. Blended pose for two tracks at equal priority.

fn two_track_animator() -> (Animator, TrackId, TrackId) {
    let mut animator = Animator::new();
    let first = static_pose_sequence(Pose::new(
        "RightArm",
        CFrame::new(0.0, 1.0, 0.0) * yaw(60.0),
    ));
    let second = static_pose_sequence(Pose::new(
        "RightArm",
        CFrame::new(0.0, 3.0, 0.0) * yaw(-20.0),
    ));
    let a = animator.load_animation("a", &first).unwrap();
    let b = animator.load_animation("b", &second).unwrap();
    for track in [a, b] {
        if let Some(state) = animator.track_mut(track) {
            state.set_priority(AnimationPriority::Movement);
        }
    }
    animator.play(a, 0.0, 0.5, 1.0).unwrap();
    animator.play(b, 0.0, 0.5, 1.0).unwrap();
    animator.set_time_position(a, 1.0).unwrap();
    animator.set_time_position(b, 1.0).unwrap();
    (animator, a, b)
}

#[test]
fn v13_two_track_blend() {
    let rig = animation_rig();
    let (mut animator, a, b) = two_track_animator();
    let step = animator.advance(0.0, &rig);
    let transform = step.transforms["RightArm"];
    assert!((position(transform) - Vector3::new(0.0, 2.0, 0.0)).magnitude() <= EPS);
    assert!(transform.rotation().angle_between(yaw(20.0)) <= EPS);
    assert_matrix(
        transform,
        [
            0.939_692_6,
            0.0,
            0.342_020_14,
            0.0,
            1.0,
            0.0,
            -0.342_020_14,
            0.0,
            0.939_692_6,
        ],
    );

    animator.adjust_weight(a, 0.75, 0.0).unwrap();
    animator.adjust_weight(b, 0.25, 0.0).unwrap();
    let step = animator.advance(0.0, &rig);
    let transform = step.transforms["RightArm"];
    assert!((position(transform) - Vector3::new(0.0, 1.5, 0.0)).magnitude() <= EPS);
    assert!(
        transform.rotation().angle_between(yaw(40.628_21)) <= 1e-4,
        "yaw was {}",
        joint_rotation(&step)
    );
}

// V14. Priority override and budget.

fn priority_animator(
    a_priority: AnimationPriority,
    b_priority: AnimationPriority,
    a_weight: f32,
    b_weight: f32,
) -> (Animator, TrackId, TrackId) {
    let mut animator = Animator::new();
    let first = static_pose_sequence(Pose::new("RightArm", CFrame::new(0.0, 2.0, 0.0)));
    let second = static_pose_sequence(Pose::new("RightArm", CFrame::IDENTITY));
    let a = animator.load_animation("a", &first).unwrap();
    let b = animator.load_animation("b", &second).unwrap();
    if let Some(state) = animator.track_mut(a) {
        state.set_priority(a_priority);
    }
    if let Some(state) = animator.track_mut(b) {
        state.set_priority(b_priority);
    }
    animator.play(a, 0.0, a_weight, 1.0).unwrap();
    animator.play(b, 0.0, b_weight, 1.0).unwrap();
    animator.set_time_position(a, 1.0).unwrap();
    animator.set_time_position(b, 1.0).unwrap();
    (animator, a, b)
}

#[test]
fn v14_priority_budget() {
    let rig = animation_rig();
    let (mut animator, _, _) = priority_animator(
        AnimationPriority::Action,
        AnimationPriority::Movement,
        0.5,
        1.0,
    );
    let step = animator.advance(0.0, &rig);
    assert!(
        (position(step.transforms["RightArm"]) - Vector3::new(0.0, 1.0, 0.0)).magnitude() <= EPS
    );

    let (mut animator, _, _) = priority_animator(
        AnimationPriority::Action,
        AnimationPriority::Movement,
        1.0,
        1.0,
    );
    let step = animator.advance(0.0, &rig);
    assert!(
        (position(step.transforms["RightArm"]) - Vector3::new(0.0, 2.0, 0.0)).magnitude() <= EPS
    );

    let (mut animator, _, _) = priority_animator(
        AnimationPriority::Action,
        AnimationPriority::Action,
        1.0,
        1.0,
    );
    let step = animator.advance(0.0, &rig);
    assert!(
        (position(step.transforms["RightArm"]) - Vector3::new(0.0, 1.0, 0.0)).magnitude() <= EPS
    );
}

// V15. Motor6D transform and the joint equation.

#[test]
fn v15_motor6d_joint_math() {
    let mut rig = Rig::new(
        vec![
            RigPart::new("Torso", CFrame::new(10.0, 0.0, 0.0)),
            RigPart::new("RightArm", CFrame::IDENTITY),
            RigPart::new("Hand", CFrame::IDENTITY),
        ],
        vec![
            Motor6D::new("Torso", "RightArm", CFrame::new(0.0, 1.0, 0.0), yaw(90.0)),
            Motor6D::new("RightArm", "Hand", CFrame::IDENTITY, CFrame::IDENTITY),
        ],
    );
    let c0 = rig.joints()[0].c0;
    let c1 = rig.joints()[0].c1;
    let mut transforms = std::collections::BTreeMap::new();
    transforms.insert(
        "RightArm".to_owned(),
        CFrame::new(0.0, 2.0, 0.0) * yaw(20.0),
    );
    transforms.insert("Hand".to_owned(), CFrame::IDENTITY);
    rig.apply_transforms(&transforms);

    let arm = rig.part_cframe("RightArm").unwrap();
    assert!((position(arm) - Vector3::new(10.0, 3.0, 0.0)).magnitude() <= EPS);
    assert!(arm.rotation().angle_between(yaw(-70.0)) <= EPS);
    assert_matrix(
        arm,
        [
            0.342_020_14,
            0.0,
            -0.939_692_6,
            0.0,
            1.0,
            0.0,
            0.939_692_6,
            0.0,
            0.342_020_14,
        ],
    );
    // The child joint read the freshly updated Part0.CFrame.
    let hand = rig.part_cframe("Hand").unwrap();
    assert!((position(hand) - Vector3::new(10.0, 3.0, 0.0)).magnitude() <= EPS);
    assert!(hand.rotation().angle_between(yaw(-70.0)) <= EPS);
    // C0 and C1 are unchanged.
    assert_eq!(rig.joints()[0].c0, c0);
    assert_eq!(rig.joints()[0].c1, c1);
}

// V16. Markers and KeyframeReached.

fn marker_sequence(second_name: &str) -> KeyframeSequence {
    let mut sequence = KeyframeSequence::new();
    sequence.add_keyframe(Keyframe::new(0.0, "Start"));
    let mut hit = Keyframe::new(0.5, second_name);
    hit.add_marker(rbx_anim::KeyframeMarker::new("Footstep", "left"));
    hit.add_marker(rbx_anim::KeyframeMarker::new("Dust", "1"));
    sequence.add_keyframe(hit);
    sequence.add_keyframe(Keyframe::new(1.0, "End"));
    sequence
}

fn marker_track(sequence: &KeyframeSequence) -> (Animator, TrackId, Rig) {
    let rig = animation_rig();
    let mut animator = Animator::new();
    let track = animator.load_animation("clip", sequence).unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    animator.set_time_position(track, 0.4).unwrap();
    (animator, track, rig)
}

#[test]
fn v16_markers_and_keyframe_reached() {
    let sequence = marker_sequence("Hit");
    let (mut animator, track, rig) = marker_track(&sequence);
    let step = animator.advance(0.2, &rig);
    let expected = vec![
        rbx_anim::AnimationEvent::MarkerReached {
            track,
            marker: "Footstep".to_owned(),
            value: "left".to_owned(),
        },
        rbx_anim::AnimationEvent::MarkerReached {
            track,
            marker: "Dust".to_owned(),
            value: "1".to_owned(),
        },
        rbx_anim::AnimationEvent::KeyframeReached {
            track,
            name: "Hit".to_owned(),
        },
    ];
    assert_eq!(step.events, expected);

    // A keyframe with the default name fires markers but not KeyframeReached.
    let sequence = marker_sequence("Keyframe");
    let (mut animator, _, rig) = marker_track(&sequence);
    let step = animator.advance(0.2, &rig);
    assert!(
        step.events
            .iter()
            .all(|event| { !matches!(event, rbx_anim::AnimationEvent::KeyframeReached { .. }) })
    );
    assert_eq!(
        step.events
            .iter()
            .filter(|event| matches!(event, rbx_anim::AnimationEvent::MarkerReached { .. }))
            .count(),
        2
    );

    // A TimePosition jump suppresses the skipped events.
    let sequence = marker_sequence("Hit");
    let (mut animator, track, rig) = marker_track(&sequence);
    animator.set_time_position(track, 0.6).unwrap();
    let step = animator.advance(0.2, &rig);
    assert!(
        step.events.is_empty(),
        "unexpected events: {:?}",
        step.events
    );
}

// V17. Looping and speed.

fn looping_sequence() -> KeyframeSequence {
    let mut sequence = KeyframeSequence::new();
    sequence.set_looped(true);
    let mut start = Keyframe::unnamed(0.0);
    start.add_pose(Pose::new("RightArm", CFrame::IDENTITY));
    start.add_marker(rbx_anim::KeyframeMarker::new("AtZero", "0"));
    let mut late = Keyframe::unnamed(0.95);
    late.add_marker(rbx_anim::KeyframeMarker::new("Late", "late"));
    let mut early = Keyframe::unnamed(0.05);
    early.add_marker(rbx_anim::KeyframeMarker::new("Early", "early"));
    let mut end = Keyframe::unnamed(1.0);
    end.add_pose(Pose::new("RightArm", yaw(90.0)));
    sequence.add_keyframe(start);
    sequence.add_keyframe(late);
    sequence.add_keyframe(early);
    sequence.add_keyframe(end);
    sequence
}

#[test]
fn v17_looping_and_speed() {
    let rig = animation_rig();
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &looping_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    animator.set_time_position(track, 0.9).unwrap();
    let step = animator.advance(0.2, &rig);
    close_time(animator.track(track).unwrap().time_position(), 0.1);
    assert_eq!(
        step.events,
        vec![
            rbx_anim::AnimationEvent::MarkerReached {
                track,
                marker: "Late".to_owned(),
                value: "late".to_owned(),
            },
            rbx_anim::AnimationEvent::DidLoop { track },
            rbx_anim::AnimationEvent::MarkerReached {
                track,
                marker: "AtZero".to_owned(),
                value: "0".to_owned(),
            },
            rbx_anim::AnimationEvent::MarkerReached {
                track,
                marker: "Early".to_owned(),
                value: "early".to_owned(),
            },
        ]
    );

    // Exactly Length wraps to zero, applies the time-zero pose and fires
    // DidLoop.
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &looping_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    animator.set_time_position(track, 0.9).unwrap();
    let step = animator.advance(0.1, &rig);
    close_time(animator.track(track).unwrap().time_position(), 0.0);
    assert_eq!(
        step.events
            .iter()
            .filter(|event| matches!(event, rbx_anim::AnimationEvent::DidLoop { .. }))
            .count(),
        1
    );
    assert!(step.events.iter().any(|event| matches!(
        event,
        rbx_anim::AnimationEvent::MarkerReached { marker, .. } if marker == "AtZero"
    )));
    assert!(
        step.transforms["RightArm"]
            .rotation()
            .angle_between(CFrame::IDENTITY.rotation())
            <= EPS
    );

    // Speed 2 advances by 0.2 per 0.1 s update.
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &looping_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 2.0).unwrap();
    let _ = animator.advance(0.1, &rig);
    close_time(animator.track(track).unwrap().time_position(), 0.2);

    // Negative speed wraps from 0.1 back to 0.9 and fires DidLoop.
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &looping_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    animator.set_time_position(track, 0.1).unwrap();
    animator.adjust_speed(track, -1.0).unwrap();
    let step = animator.advance(0.2, &rig);
    close_time(animator.track(track).unwrap().time_position(), 0.9);
    assert_eq!(
        step.events
            .iter()
            .filter(|event| matches!(event, rbx_anim::AnimationEvent::DidLoop { .. }))
            .count(),
        1
    );
}

#[test]
fn empty_goal_table_completes_on_first_update() {
    let target = TargetId(1);
    let mut store = PropertyStore::new();
    let mut service = TweenService::new();
    let id = service.create(target, TweenInfo::new(), Vec::new());
    assert!(service.play(id, &mut store).unwrap().is_empty());
    let advance = service.advance(0.0, &mut store);
    assert_eq!(advance.events.len(), 1);
    assert_eq!(advance.events[0].state, PlaybackState::Completed);
    assert_eq!(service.playback_state(id), Some(PlaybackState::Completed));
}

#[test]
fn second_stop_is_ignored() {
    let rig = animation_rig();
    let mut animator = Animator::new();
    let track = animator
        .load_animation("clip", &length_two_sequence())
        .unwrap();
    animator.play(track, 0.0, 1.0, 1.0).unwrap();
    let first = animator.stop(track, 1.0).unwrap();
    assert!(
        first
            .iter()
            .any(|event| matches!(event, rbx_anim::AnimationEvent::Stopped { .. }))
    );
    let second = animator.stop(track, 1.0).unwrap();
    assert!(second.is_empty());
    let _ = rig;
}
