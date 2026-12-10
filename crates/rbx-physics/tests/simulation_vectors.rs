//! The simulation vector groups of `docs/spec/physics.md`: gravity and the
//! fall plane (4.3), touch events (4.5), rigid joints and constraints (4.6)
//! and sleep (4.7), plus the `frame-pipeline.md` worldstep schedule.
//!
//! Every test is deterministic and advances worldsteps directly through
//! [`World::step_worldsteps`] or the frame accumulator.

use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    ActuatorType, AlignOrientation, AlignPosition, AngularVelocity, BASE_TIMESTEP, BallSocket,
    ConstraintDesc, ConstraintId, ConstraintKind, Hinge, LinearVelocity, PartDesc, PartId,
    PartShape, PhysicalProperties, PhysicsError, Prismatic, Rod, Rope, SleepState, SolverRate,
    Spring, StepReport, TouchKind, VectorForce, VelocityConstraintMode, World,
};

fn vec3(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn block(size: Vector3, at: Vector3) -> PartDesc {
    PartDesc {
        shape: PartShape::Block,
        size,
        cframe: CFrame::from_position(at),
        ..PartDesc::default()
    }
}

fn anchored(size: Vector3, at: Vector3) -> PartDesc {
    PartDesc {
        shape: PartShape::Block,
        size,
        cframe: CFrame::from_position(at),
        anchored: true,
        ..PartDesc::default()
    }
}

/// An anchored part that cannot collide, used as a constraint anchor.
fn ghost(size: Vector3, at: Vector3) -> PartDesc {
    PartDesc {
        shape: PartShape::Block,
        size,
        cframe: CFrame::from_position(at),
        anchored: true,
        can_collide: false,
        ..PartDesc::default()
    }
}

fn elastic_zero(mut desc: PartDesc) -> PartDesc {
    desc.custom_physical_properties = Some(PhysicalProperties {
        density: 0.7,
        friction: 0.3,
        elasticity: 0.0,
        friction_weight: 1.0,
        elasticity_weight: 1.0,
    });
    desc
}

fn steps(world: &mut World, count: u32) -> Vec<StepReport> {
    let mut reports = Vec::new();
    let mut remaining = count;
    while remaining > 0 {
        let chunk = remaining.min(16);
        reports.push(world.step_worldsteps(chunk));
        remaining -= chunk;
    }
    reports
}

fn all_events(reports: &[StepReport], kind: TouchKind) -> Vec<(PartId, PartId)> {
    reports
        .iter()
        .flat_map(|report| report.events_of(kind))
        .map(|event| (event.part, event.other))
        .collect()
}

fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} is not within {tolerance} of {expected}"
    );
}

fn assert_vec(actual: Vector3, expected: Vector3, tolerance: f32) {
    assert!(
        (actual - expected).magnitude() <= tolerance,
        "{actual:?} is not within {tolerance} of {expected:?}"
    );
}

// ==== 4.3 Gravity and the fall plane =====================================

#[test]
fn g1_g2_g3_gravity_and_free_fall() {
    let mut world = World::new();
    assert_close(world.gravity(), 196.2, 1e-4);
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 100.0, 0.0)));
    world.step_worldsteps(1);
    assert_close(
        world.part(part).unwrap().assembly_linear_velocity().y,
        -0.8175,
        1e-4,
    );
    steps(&mut world, 239);
    assert_close(
        world.part(part).unwrap().assembly_linear_velocity().y,
        -196.2,
        1e-2,
    );
    // Semi-implicit Euler: displacement after n steps is -g dt² n(n+1)/2.
    let y = world.part(part).unwrap().cframe().y();
    let expected = 100.0 - 0.5 * 196.2 * BASE_TIMESTEP * BASE_TIMESTEP * 240.0 * 241.0;
    assert_close(y, expected, 0.5);
}

#[test]
fn g4_g5_gravity_variants() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 10.0, 0.0)));
    steps(&mut world, 10);
    assert_eq!(
        world.part(part).unwrap().assembly_linear_velocity(),
        Vector3::ZERO
    );
    assert_close(world.part(part).unwrap().cframe().y(), 10.0, 1e-6);

    let mut world = World::new();
    world.set_gravity(-50.0).unwrap();
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 10.0, 0.0)));
    world.step_worldsteps(1);
    assert_close(
        world.part(part).unwrap().assembly_linear_velocity().y,
        50.0 / 240.0,
        1e-4,
    );
    assert!(world.set_gravity(f32::NAN).is_err());
    assert_eq!(world.gravity(), -50.0);
}

#[test]
fn g6_anchored_part_ignores_gravity() {
    let mut world = World::new();
    let part = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 10.0, 0.0)));
    steps(&mut world, 240);
    assert_eq!(
        world.part(part).unwrap().cframe(),
        CFrame::new(0.0, 10.0, 0.0)
    );
    assert_eq!(
        world.part(part).unwrap().assembly_linear_velocity(),
        Vector3::ZERO
    );
    assert_eq!(world.num_awake_parts(), 0);
}

#[test]
fn g7_g13_fall_plane() {
    let mut world = World::new();
    let below = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, -500.001, 0.0)));
    let above = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(4.0, -499.999, 0.0)));
    let report = world.step_worldsteps(1);
    assert_eq!(report.fell, vec![below]);
    assert!(world.part(below).is_none());
    assert!(world.part(above).is_some());

    let mut world = World::new();
    let part = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, -600.0, 0.0)));
    world.set_fall_height_enabled(false);
    world.step_worldsteps(1);
    assert!(world.part(part).is_some());

    let mut world = World::new();
    let part = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, -600.0, 0.0)));
    let report = world.step_worldsteps(1);
    assert_eq!(report.fell, vec![part]);
    assert!(world.part(part).is_none());

    let mut world = World::new();
    world.set_fallen_parts_destroy_height(-100_000.0).unwrap();
    assert_close(world.fallen_parts_destroy_height(), -50_000.0, 1e-3);
    world.set_fallen_parts_destroy_height(100_000.0).unwrap();
    assert_close(world.fallen_parts_destroy_height(), 50_000.0, 1e-3);
    assert!(
        world
            .set_fallen_parts_destroy_height(f32::INFINITY)
            .is_err()
    );
}

#[test]
fn g12_fall_plane_removes_a_part_from_the_world() {
    let mut world = World::new();
    let falling = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, -500.5, 0.0)));
    world.set_gravity(0.0).unwrap();
    let report = world.step_worldsteps(1);
    assert_eq!(report.fell, vec![falling]);
    assert_eq!(world.part_count(), 0);
}

// ==== frame-pipeline worldsteps =========================================

#[test]
fn v5_worldsteps_per_frame() {
    let mut world = World::new();
    assert_eq!(world.step(1.0 / 60.0).worldsteps, 4);
    assert_eq!(world.step(1.0 / 240.0).worldsteps, 1);
    assert_eq!(world.step(1.0 / 120.0).worldsteps, 2);
    assert_eq!(world.step(1.0 / 30.0).worldsteps, 8);
    assert_eq!(world.step(1.0 / 12.0).worldsteps, 16);
    assert_eq!(world.step(1.0 / 5.0).worldsteps, 16);
    assert_eq!(world.step(0.0).worldsteps, 0);
    assert_eq!(world.step(f32::NAN).worldsteps, 0);

    let mut world = World::new();
    let mut total = 0;
    for _ in 0..60 {
        total += world.step(1.0 / 60.0).worldsteps;
    }
    assert_eq!(total, 240);

    // `sim_delta` is the quantised step count, not the wall delta.
    let mut world = World::new();
    let report = world.step(1.0 / 5.0);
    assert_eq!(report.worldsteps, 16);
    assert_close(report.sim_delta, 16.0 * BASE_TIMESTEP, 1e-7);

    // The explicit worldstep API is capped and does not touch the accumulator.
    let mut world = World::new();
    assert_eq!(world.step_worldsteps(100).worldsteps, 16);
    assert_eq!(world.step_worldsteps(0).worldsteps, 0);
    assert_eq!(world.step_worldsteps(7).worldsteps, 7);
}

#[test]
fn adaptive_island_rates() {
    let mut world = World::new();
    world.set_physics_stepping_method(rbx_physics::PhysicsSteppingMethod::Adaptive);
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 100.0, 0.0)));
    world.set_island_rate(part, SolverRate::Hz120);
    world.step_worldsteps(1);
    assert_eq!(
        world.part(part).unwrap().assembly_linear_velocity(),
        Vector3::ZERO,
        "120 Hz island is not due on the first base step"
    );
    world.step_worldsteps(1);
    let velocity = world.part(part).unwrap().assembly_linear_velocity();
    assert_close(velocity.y, -196.2 * 2.0 * BASE_TIMESTEP, 1e-3);
    // A 60 Hz island advances every fourth base step with dt = 4/240.
    let mut world = World::new();
    world.set_physics_stepping_method(rbx_physics::PhysicsSteppingMethod::Adaptive);
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 100.0, 0.0)));
    world.set_island_rate(part, SolverRate::Hz60);
    world.step_worldsteps(4);
    let velocity = world.part(part).unwrap().assembly_linear_velocity();
    assert_close(velocity.y, -196.2 * 4.0 * BASE_TIMESTEP, 1e-3);
}

// ==== 4.7 Sleep ==========================================================

fn resting_block_world() -> (World, PartId, PartId) {
    let mut world = World::new();
    let floor = world.add_part(&anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0)));
    let block = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 1.0, 0.0)));
    (world, floor, block)
}

#[test]
fn s1_s2_s3_dwell() {
    let (mut world, floor, block) = resting_block_world();
    let _ = floor;
    steps(&mut world, 96); // 0.4 s
    assert_eq!(world.sleep_state(block), Some(SleepState::Awake));
    steps(&mut world, 48); // 0.6 s total
    assert_eq!(world.sleep_state(block), Some(SleepState::Sleeping));
    assert_eq!(world.num_awake_parts(), 0);
    let resting = world.part(block).unwrap().cframe().y();
    steps(&mut world, 120);
    assert_close(world.part(block).unwrap().cframe().y(), resting, 1e-4);

    let mut world = World::new();
    world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    steps(&mut world, 120);
    assert_eq!(world.num_awake_parts(), 0, "anchored parts are never awake");
}

#[test]
fn s4_free_fall_never_sleeps() {
    let mut world = World::new();
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 100.0, 0.0)));
    world.set_assembly_linear_velocity(part, vec3(0.0, 196.2, 0.0));
    steps(&mut world, 480);
    assert_eq!(world.sleep_state(part), Some(SleepState::Awake));
}

fn zero_gravity_world() -> World {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    world
}

#[test]
fn s5_s6_linear_sleep_threshold() {
    let mut world = zero_gravity_world();
    let slow = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    world.set_assembly_linear_velocity(slow, vec3(0.2, 0.0, 0.0));
    steps(&mut world, 144);
    assert_eq!(world.sleep_state(slow), Some(SleepState::Sleeping));

    let mut world = zero_gravity_world();
    let fast = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    world.set_assembly_linear_velocity(fast, vec3(0.4, 0.0, 0.0));
    steps(&mut world, 240);
    assert_eq!(world.sleep_state(fast), Some(SleepState::Awake));
}

#[test]
fn s7_s8_rotational_sleep_threshold() {
    let mut world = zero_gravity_world();
    let fast = world.add_part(&block(vec3(4.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    world.set_assembly_angular_velocity(fast, vec3(0.0, 0.2, 0.0));
    steps(&mut world, 240);
    assert_eq!(world.sleep_state(fast), Some(SleepState::Awake));

    let mut world = zero_gravity_world();
    let slow = world.add_part(&block(vec3(4.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    world.set_assembly_angular_velocity(slow, vec3(0.0, 0.15, 0.0));
    steps(&mut world, 240);
    assert_eq!(world.sleep_state(slow), Some(SleepState::Sleeping));
}

fn neighbour_world(speed: f32) -> (World, PartId, PartId) {
    let mut world = zero_gravity_world();
    let base = world.add_part(&ghost(vec3(1.0, 1.0, 1.0), vec3(0.0, 0.0, 0.0)));
    let neighbour = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(4.0, 0.0, 0.0)));
    let sleeper = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(8.0, 0.0, 0.0)));
    let a0 = world.add_attachment(base, CFrame::IDENTITY).unwrap();
    let a1 = world.add_attachment(sleeper, CFrame::IDENTITY).unwrap();
    // A spring with zero stiffness has no mechanical effect but is a
    // constraint, so it induces sleep-checking.
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::Spring(Spring {
            stiffness: 0.0,
            damping: 0.0,
            ..Spring::default()
        }),
        Some(a0),
        Some(a1),
    ));
    // Link neighbour and sleeper by a spring too, so they share a mechanism.
    let a2 = world.add_attachment(neighbour, CFrame::IDENTITY).unwrap();
    let a3 = world.add_attachment(sleeper, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::Spring(Spring {
            stiffness: 0.0,
            damping: 0.0,
            ..Spring::default()
        }),
        Some(a2),
        Some(a3),
    ));
    world.set_assembly_linear_velocity(neighbour, vec3(speed, 0.0, 0.0));
    (world, neighbour, sleeper)
}

#[test]
fn s9_s10_neighbour_wake_thresholds() {
    let (mut world, neighbour, sleeper) = neighbour_world(0.6);
    steps(&mut world, 240);
    assert_eq!(
        world.sleep_state(sleeper),
        Some(SleepState::Awake),
        "0.6 exceeds the 0.48 neighbour threshold"
    );
    let _ = neighbour;

    let (mut world, neighbour, sleeper) = neighbour_world(0.4);
    steps(&mut world, 240);
    assert_eq!(
        world.sleep_state(sleeper),
        Some(SleepState::SleepChecking),
        "0.4 is below the 0.48 neighbour threshold"
    );
    let _ = neighbour;
}

#[test]
fn s11_velocity_write_wakes() {
    let mut world = zero_gravity_world();
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    steps(&mut world, 130);
    assert_eq!(world.sleep_state(part), Some(SleepState::Sleeping));
    world.set_assembly_linear_velocity(part, vec3(1.0, 0.0, 0.0));
    world.step_worldsteps(1);
    assert_eq!(world.sleep_state(part), Some(SleepState::Awake));
    let x = world.part(part).unwrap().cframe().x();
    assert_close(x, 1.0 / 240.0, 1e-4);
}

fn contact_wake_world(speed: f32) -> (World, PartId, PartId) {
    let mut world = zero_gravity_world();
    let sleeper = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    steps(&mut world, 130);
    assert_eq!(world.sleep_state(sleeper), Some(SleepState::Sleeping));
    let mover = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(-3.0, 0.0, 0.0)));
    world.set_assembly_linear_velocity(mover, vec3(speed, 0.0, 0.0));
    (world, sleeper, mover)
}

#[test]
fn s12_s13_sleeping_body_wake_from_contact() {
    let (mut world, sleeper, _mover) = contact_wake_world(2.0);
    steps(&mut world, 240);
    assert_eq!(world.sleep_state(sleeper), Some(SleepState::Awake));

    let (mut world, sleeper, _mover) = contact_wake_world(0.5);
    steps(&mut world, 600);
    assert_eq!(world.sleep_state(sleeper), Some(SleepState::Sleeping));
}

#[test]
fn s14_actuated_thresholds() {
    let mut world = zero_gravity_world();
    let base = world.add_part(&ghost(vec3(1.0, 1.0, 1.0), vec3(0.0, 0.0, 0.0)));
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 2.0, 0.0)));
    let a0 = world.add_attachment(base, CFrame::IDENTITY).unwrap();
    let a1 = world.add_attachment(part, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::Torque(rbx_physics::Torque {
            torque: vec3(0.0, 1e-9, 0.0),
            reaction_torque_enabled: true,
            ..rbx_physics::Torque::default()
        }),
        Some(a0),
        Some(a1),
    ));
    world.set_assembly_linear_velocity(part, vec3(0.2, 0.0, 0.0));
    steps(&mut world, 240);
    assert_eq!(
        world.sleep_state(part),
        Some(SleepState::Awake),
        "0.2 exceeds the halved actuated threshold of 0.165"
    );
}

// ==== 4.5 Touch =========================================================

fn inelastic_floor() -> PartDesc {
    PartDesc {
        custom_physical_properties: Some(PhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
        }),
        ..anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0))
    }
}

fn touch_floor_world() -> (World, PartId, PartId) {
    let mut world = World::new();
    let floor = world.add_part(&inelastic_floor());
    let block = world.add_part(&elastic_zero(block(
        vec3(2.0, 2.0, 2.0),
        vec3(0.0, 4.0, 0.0),
    )));
    (world, floor, block)
}

#[test]
fn t1_t2_drop_and_separation() {
    let (mut world, floor, block) = touch_floor_world();
    let reports = steps(&mut world, 480);
    let touched = all_events(&reports, TouchKind::Touched);
    assert_eq!(touched, vec![(floor, block), (block, floor)]);
    assert!(all_events(&reports, TouchKind::TouchEnded).is_empty());

    world.set_assembly_linear_velocity(block, vec3(0.0, 20.0, 0.0));
    let mut ended = Vec::new();
    for _ in 0..240 {
        let report = world.step_worldsteps(1);
        ended.extend(
            report
                .events_of(TouchKind::TouchEnded)
                .map(|event| (event.part, event.other)),
        );
        if ended.len() >= 2 {
            break;
        }
    }
    assert_eq!(ended, vec![(floor, block), (block, floor)]);
}

#[test]
fn t3_teleport_is_silent_and_marks_touching() {
    let mut world = World::new();
    let floor = world.add_part(&anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0)));
    let block = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 4.0, 0.0)));
    world.set_cframe(block, CFrame::new(0.0, 0.5, 0.0));
    let reports = steps(&mut world, 60);
    assert!(all_events(&reports, TouchKind::Touched).is_empty());
    assert!(all_events(&reports, TouchKind::TouchEnded).is_empty());
    assert_eq!(world.get_touching_parts(block), vec![floor]);
}

#[test]
fn t4_can_touch_false_suppresses_events() {
    let mut world = World::new();
    let _floor = world.add_part(&anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0)));
    let block = world.add_part(&elastic_zero(block(
        vec3(2.0, 2.0, 2.0),
        vec3(0.0, 4.0, 0.0),
    )));
    world.set_can_touch(block, false);
    let reports = steps(&mut world, 240);
    assert!(all_events(&reports, TouchKind::Touched).is_empty());
}

#[test]
fn t5_non_collidable_touch() {
    let mut world = zero_gravity_world();
    let trigger = world.add_part(&PartDesc {
        anchored: true,
        can_collide: false,
        ..anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0))
    });
    let block = world.add_part(&PartDesc {
        can_collide: false,
        ..block(vec3(2.0, 2.0, 2.0), vec3(-5.0, 0.0, 0.0))
    });
    world.set_assembly_linear_velocity(block, vec3(5.0, 0.0, 0.0));
    let reports = steps(&mut world, 480);
    let touched = all_events(&reports, TouchKind::Touched);
    assert_eq!(touched, vec![(trigger, block), (block, trigger)]);
    let ended = all_events(&reports, TouchKind::TouchEnded);
    assert_eq!(ended, vec![(trigger, block), (block, trigger)]);
    // The block passed through.
    assert!(world.part(block).unwrap().cframe().x() > 2.0);
}

#[test]
fn t6_anchored_parts_never_touch() {
    let mut world = World::new();
    let _first = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let second = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(5.0, 0.0, 0.0)));
    world.set_cframe(second, CFrame::new(0.0, 0.0, 0.0));
    let reports = steps(&mut world, 10);
    assert!(all_events(&reports, TouchKind::Touched).is_empty());
    assert!(all_events(&reports, TouchKind::TouchEnded).is_empty());
}

fn group_world(touches_use_groups: bool) -> (World, Vec<StepReport>) {
    let mut world = World::new();
    world.register_collision_group("Ghost").unwrap();
    world
        .collision_groups_set_collidable("Ghost", "Default", false)
        .unwrap();
    world.set_touches_use_collision_groups(touches_use_groups);
    let floor = world.add_part(&PartDesc {
        collision_group: "Ghost".to_string(),
        ..anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0))
    });
    let _block = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 4.0, 0.0)));
    let reports = steps(&mut world, 240);
    let _ = floor;
    (world, reports)
}

#[test]
fn t7_t8_touches_use_collision_groups() {
    let (_world, reports) = group_world(true);
    assert!(all_events(&reports, TouchKind::Touched).is_empty());
    let (_world, reports) = group_world(false);
    assert!(!all_events(&reports, TouchKind::Touched).is_empty());
}

#[test]
fn t9_no_collision_constraint_suppresses_touch() {
    let mut world = World::new();
    let floor = world.add_part(&anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0)));
    let block = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 4.0, 0.0)));
    world.add_no_collision(floor, block).unwrap();
    let reports = steps(&mut world, 240);
    assert!(all_events(&reports, TouchKind::Touched).is_empty());
}

#[test]
fn t10_can_touch_change_is_silent() {
    let mut world = World::new();
    let _floor = world.add_part(&inelastic_floor());
    let block = world.add_part(&elastic_zero(block(
        vec3(2.0, 2.0, 2.0),
        vec3(0.0, 4.0, 0.0),
    )));
    let reports = steps(&mut world, 240);
    assert_eq!(all_events(&reports, TouchKind::Touched).len(), 2);
    world.set_can_touch(block, false);
    world.set_assembly_linear_velocity(block, vec3(0.0, 50.0, 0.0));
    let reports = steps(&mut world, 120);
    assert!(all_events(&reports, TouchKind::TouchEnded).is_empty());
}

#[test]
fn t11_pair_dispatch_order() {
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        ..inelastic_floor()
    });
    let second = world.add_part(&elastic_zero(block(
        vec3(2.0, 2.0, 2.0),
        vec3(0.0, 4.0, 0.0),
    )));
    let reports = steps(&mut world, 240);
    let touched: Vec<_> = reports
        .iter()
        .flat_map(|report| report.events_of(TouchKind::Touched))
        .collect();
    assert_eq!(touched.len(), 2);
    assert_eq!(touched[0].part, first);
    assert_eq!(touched[0].other, second);
    assert_eq!(touched[1].part, second);
    assert_eq!(touched[1].other, first);
}

#[test]
fn t12_t13_sleeping_touch_wake() {
    let (mut world, sleeper, _mover) = contact_wake_world(2.0);
    let reports = steps(&mut world, 240);
    assert_eq!(world.sleep_state(sleeper), Some(SleepState::Awake));
    assert!(!all_events(&reports, TouchKind::Touched).is_empty());

    // The spec makes no assertion about touch delivery for the slow contact;
    // only the sleep state matters.
    let (mut world, sleeper, _mover) = contact_wake_world(0.5);
    steps(&mut world, 600);
    assert_eq!(world.sleep_state(sleeper), Some(SleepState::Sleeping));
}

#[test]
fn get_touching_parts_is_a_snapshot() {
    let mut world = World::new();
    let floor = world.add_part(&anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0)));
    let block = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 1.0, 0.0)));
    world.step_worldsteps(1);
    assert_eq!(world.get_touching_parts(block), vec![floor]);
    assert_eq!(world.get_touching_parts(floor), vec![block]);
    world.set_assembly_linear_velocity(block, vec3(0.0, 10.0, 0.0));
    world.step_worldsteps(10);
    assert!(world.get_touching_parts(block).is_empty());
}

// ==== Contact generation for every shape ================================

#[test]
fn every_shape_makes_contact_with_a_block_floor() {
    for shape in PartShape::ALL {
        let mut world = World::new();
        let floor = world.add_part(&inelastic_floor());
        let desc = PartDesc {
            shape,
            size: vec3(2.0, 2.0, 2.0),
            cframe: CFrame::new(0.0, 3.0, 0.0),
            custom_physical_properties: Some(PhysicalProperties {
                density: 0.7,
                friction: 0.3,
                elasticity: 0.0,
                friction_weight: 1.0,
                elasticity_weight: 1.0,
            }),
            ..PartDesc::default()
        };
        let part = world.add_part(&desc);
        let reports = steps(&mut world, 480);
        let touching = world.get_touching_parts(part);
        assert!(
            touching.contains(&floor),
            "{} did not rest on the floor: {touching:?}",
            shape.name()
        );
        let position = world.part(part).unwrap().cframe().position();
        assert!(position.y.is_finite(), "{} produced NaN", shape.name());
        assert!(
            position.y > -1.0,
            "{} fell through the floor: {position:?}",
            shape.name()
        );
        assert!(
            !all_events(&reports, TouchKind::Touched).is_empty(),
            "{} raised no Touched",
            shape.name()
        );
    }
}

#[test]
fn curved_shapes_touch_each_other() {
    for shape in [PartShape::Ball, PartShape::Capsule] {
        let mut world = World::new();
        let cylinder = world.add_part(&PartDesc {
            shape: PartShape::Cylinder,
            size: vec3(4.0, 2.0, 2.0),
            anchored: true,
            ..PartDesc::default()
        });
        let part = world.add_part(&PartDesc {
            shape,
            size: vec3(2.0, 2.0, 2.0),
            cframe: CFrame::new(0.0, 4.0, 0.0),
            ..PartDesc::default()
        });
        let reports = steps(&mut world, 240);
        let touched: Vec<PartId> = all_events(&reports, TouchKind::Touched)
            .into_iter()
            .map(|event| event.0)
            .collect();
        assert!(
            touched.contains(&part) && touched.contains(&cylinder),
            "{shape:?} did not touch the cylinder: {touched:?}"
        );
        for body in [cylinder, part] {
            let position = world.part(body).unwrap().cframe().position();
            assert!(position.x.is_finite() && position.y.is_finite() && position.z.is_finite());
        }
    }
}

#[test]
fn welding_moving_assemblies_conserves_linear_momentum() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let moving = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let resting = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(3.0, 0.0, 0.0)));
    world.set_assembly_linear_velocity(moving, vec3(10.0, 0.0, 0.0));
    world
        .add_joint(&rbx_physics::JointDesc::new(
            rbx_physics::JointKind::Weld,
            moving,
            resting,
        ))
        .unwrap();
    // Refreshing the assemblies merges the two equal masses at 10 and 0.
    let _ = world.assembly_mass(moving).unwrap();
    let velocity = world.part(moving).unwrap().assembly_linear_velocity();
    assert_close(velocity.x, 5.0, 1e-5);
    assert_eq!(
        world.part(resting).unwrap().assembly_linear_velocity(),
        velocity
    );
}

#[test]
fn multi_part_assemblies_sleep_together() {
    let mut world = World::new();
    world.add_part(&inelastic_floor());
    let first = world.add_part(&PartDesc {
        custom_physical_properties: Some(PhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
        }),
        ..block(vec3(2.0, 2.0, 2.0), vec3(-1.5, 1.0, 0.0))
    });
    let second = world.add_part(&PartDesc {
        custom_physical_properties: Some(PhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
        }),
        ..block(vec3(2.0, 2.0, 2.0), vec3(1.5, 1.0, 0.0))
    });
    world
        .add_joint(&rbx_physics::JointDesc::new(
            rbx_physics::JointKind::WeldConstraint,
            first,
            second,
        ))
        .unwrap();
    assert_eq!(world.assembly_mass(first), world.assembly_mass(second));
    steps(&mut world, 96);
    assert_eq!(world.num_awake_parts(), 2, "0.4 s is below the dwell");
    steps(&mut world, 48);
    assert_eq!(world.sleep_state(first), Some(SleepState::Sleeping));
    assert_eq!(world.sleep_state(second), Some(SleepState::Sleeping));
    assert_eq!(world.num_awake_parts(), 0);
}

#[test]
fn upright_cylinder_rests_on_its_cap() {
    let mut world = World::new();
    world.add_part(&inelastic_floor());
    let cylinder = world.add_part(&PartDesc {
        shape: PartShape::Cylinder,
        size: vec3(2.0, 4.0, 4.0),
        cframe: CFrame::new(0.0, 2.0, 0.0) * CFrame::angles(0.0, 0.0, std::f32::consts::FRAC_PI_2),
        custom_physical_properties: Some(PhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
        }),
        ..PartDesc::default()
    });
    steps(&mut world, 480);
    let part = world.part(cylinder).unwrap();
    let axis = part.cframe().right_vector();
    let tilt = axis.angle(Vector3::Y_AXIS).to_degrees();
    assert!(tilt < 2.0, "cylinder tipped by {tilt} degrees");
    assert_close(part.cframe().y(), 1.0, 0.05);
}

// ==== 4.6 Constraints ===================================================

#[test]
fn j1_j3_rigid_joint_poses() {
    // J1: a weld projects its anchored partner.
    let mut world = World::new();
    let part0 = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let part1 = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(20.0, 0.0, 0.0)));
    let mut desc = rbx_physics::JointDesc::new(rbx_physics::JointKind::Weld, part0, part1);
    desc.c0 = CFrame::new(0.0, 2.0, 0.0);
    desc.c1 = CFrame::new(0.0, 1.0, 0.0);
    world.add_joint(&desc).unwrap();
    world.step_worldsteps(1);
    assert_vec(
        world.part(part1).unwrap().cframe().position(),
        vec3(0.0, 1.0, 0.0),
        1e-4,
    );

    // J2/J3: a Motor6D adds its Transform.
    let mut world = World::new();
    let part0 = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let part1 = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(20.0, 0.0, 0.0)));
    let mut desc = rbx_physics::JointDesc::new(rbx_physics::JointKind::Motor6D, part0, part1);
    desc.c0 = CFrame::new(0.0, 2.0, 0.0);
    desc.transform = CFrame::new(0.0, 0.0, 3.0);
    world.add_joint(&desc).unwrap();
    world.step_worldsteps(1);
    assert_vec(
        world.part(part1).unwrap().cframe().position(),
        vec3(0.0, 2.0, 3.0),
        1e-4,
    );

    let mut world = World::new();
    let part0 = world.add_part(&anchored(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let part1 = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(20.0, 0.0, 0.0)));
    let mut desc = rbx_physics::JointDesc::new(rbx_physics::JointKind::Motor6D, part0, part1);
    desc.c0 = CFrame::new(0.0, 2.0, 0.0);
    desc.c1 = CFrame::new(0.0, 1.0, 0.0);
    desc.transform = CFrame::new(0.0, 0.0, 3.0);
    world.add_joint(&desc).unwrap();
    world.step_worldsteps(1);
    assert_vec(
        world.part(part1).unwrap().cframe().position(),
        vec3(0.0, 1.0, 3.0),
        1e-4,
    );
}

fn hinge_world(hinge: Hinge) -> (World, ConstraintId) {
    let mut world = World::new();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let arm = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 2.0, 0.0)));
    let a0 = world
        .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
        .unwrap();
    let a1 = world
        .add_attachment(arm, CFrame::new(0.0, -1.0, 0.0))
        .unwrap();
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Hinge(hinge),
            Some(a0),
            Some(a1),
        ))
        .unwrap();
    (world, id)
}

#[test]
fn j4_hinge_servo_respects_limits() {
    let (mut world, id) = hinge_world(Hinge {
        limits_enabled: true,
        lower_angle: -30.0,
        upper_angle: 60.0,
        actuator_type: ActuatorType::Servo,
        target_angle: 100.0,
        ..Hinge::default()
    });
    steps(&mut world, 480);
    let angle = world.constraint_current_angle(id).unwrap();
    assert_close(angle, 60.0, 0.5);
    assert!(world.constraint_active(id));
}

#[test]
fn j4b_hinge_motor_and_lower_limit() {
    let (mut world, id) = hinge_world(Hinge {
        limits_enabled: true,
        lower_angle: -30.0,
        upper_angle: 60.0,
        actuator_type: ActuatorType::Servo,
        target_angle: -90.0,
        ..Hinge::default()
    });
    steps(&mut world, 480);
    assert_close(world.constraint_current_angle(id).unwrap(), -30.0, 0.5);
}

#[test]
fn j5_prismatic_servo_respects_limits() {
    let mut world = World::new();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let slider = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 2.0, 0.0)));
    let a0 = world
        .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
        .unwrap();
    let a1 = world
        .add_attachment(slider, CFrame::new(0.0, -1.0, 0.0))
        .unwrap();
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Prismatic(Prismatic {
                limits_enabled: true,
                lower_limit: -2.0,
                upper_limit: 4.0,
                actuator_type: ActuatorType::Servo,
                target_position: 10.0,
                ..Prismatic::default()
            }),
            Some(a0),
            Some(a1),
        ))
        .unwrap();
    steps(&mut world, 480);
    assert_close(world.constraint_current_position(id).unwrap(), 4.0, 0.001);
}

#[test]
fn j6_spring_settles_at_free_length() {
    for stiffness in [100.0_f32, 250.0] {
        let mut world = World::new();
        world.set_gravity(0.0).unwrap();
        let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
        let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 7.0, 0.0)));
        let a0 = world
            .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
            .unwrap();
        let a1 = world
            .add_attachment(body, CFrame::new(0.0, -1.0, 0.0))
            .unwrap();
        let id = world
            .add_constraint(&ConstraintDesc::new(
                ConstraintKind::Spring(Spring {
                    free_length: 5.0,
                    stiffness,
                    damping: 5.0,
                    ..Spring::default()
                }),
                Some(a0),
                Some(a1),
            ))
            .unwrap();
        steps(&mut world, 960);
        assert_close(world.constraint_current_distance(id).unwrap(), 5.0, 0.01);
    }
}

#[test]
fn j7_rope_never_stays_longer_than_its_length() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 9.0, 0.0)));
    let a0 = world
        .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
        .unwrap();
    let a1 = world
        .add_attachment(body, CFrame::new(0.0, -1.0, 0.0))
        .unwrap();
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Rope(Rope {
                length: 5.0,
                ..Rope::default()
            }),
            Some(a0),
            Some(a1),
        ))
        .unwrap();
    for _ in 0..120 {
        world.step_worldsteps(1);
        assert_close(world.constraint_current_distance(id).unwrap(), 5.0, 0.01);
    }
    // The rope lets the parts approach freely.
    world.set_assembly_linear_velocity(body, vec3(0.0, -10.0, 0.0));
    world.step_worldsteps(1);
    assert!(world.constraint_current_distance(id).unwrap() < 5.0);
}

#[test]
fn rope_winch_pulls_toward_the_target() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 9.0, 0.0)));
    let a0 = world
        .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
        .unwrap();
    let a1 = world
        .add_attachment(body, CFrame::new(0.0, -1.0, 0.0))
        .unwrap();
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Rope(Rope {
                length: 10.0,
                winch_enabled: true,
                winch_target: 4.0,
                winch_speed: 2.0,
                winch_force: 10_000.0,
                ..Rope::default()
            }),
            Some(a0),
            Some(a1),
        ))
        .unwrap();
    steps(&mut world, 480);
    // A rope only pulls: the winch reels the body in and the body coasts past
    // the target once the rope goes slack.
    assert!(world.constraint_current_distance(id).unwrap() < 4.5);
}

#[test]
fn j8_rod_holds_its_length() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 7.0, 0.0)));
    let a0 = world
        .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
        .unwrap();
    let a1 = world
        .add_attachment(body, CFrame::new(0.0, -1.0, 0.0))
        .unwrap();
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Rod(Rod {
                length: 5.0,
                ..Rod::default()
            }),
            Some(a0),
            Some(a1),
        ))
        .unwrap();
    for _ in 0..480 {
        world.step_worldsteps(1);
        assert_close(world.constraint_current_distance(id).unwrap(), 5.0, 0.01);
    }
    // A push toward the anchor is resisted too.
    world.set_assembly_linear_velocity(body, vec3(0.0, -20.0, 0.0));
    steps(&mut world, 30);
    assert_close(world.constraint_current_distance(id).unwrap(), 5.0, 0.01);
}

#[test]
fn j10_align_position_reaches_the_target() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let target = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(3.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let a0 = world.add_attachment(body, CFrame::IDENTITY).unwrap();
    let a1 = world.add_attachment(target, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::AlignPosition(AlignPosition::default()),
        Some(a0),
        Some(a1),
    ));
    steps(&mut world, 600);
    assert_vec(
        world.part(body).unwrap().cframe().position(),
        vec3(3.0, 0.0, 0.0),
        0.01,
    );
}

#[test]
fn j11_align_orientation_reaches_the_target() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let target = world.add_part(&PartDesc {
        cframe: CFrame::angles(0.0, std::f32::consts::FRAC_PI_2, 0.0),
        ..ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 5.0, 0.0))
    });
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let a0 = world.add_attachment(body, CFrame::IDENTITY).unwrap();
    let a1 = world.add_attachment(target, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::AlignOrientation(AlignOrientation::default()),
        Some(a0),
        Some(a1),
    ));
    steps(&mut world, 960);
    let error = world
        .part(body)
        .unwrap()
        .cframe()
        .rotation()
        .angle_between(CFrame::angles(0.0, std::f32::consts::FRAC_PI_2, 0.0));
    assert!(
        error.to_degrees() <= 0.5,
        "orientation error {} degrees",
        error.to_degrees()
    );
}

#[test]
fn j12_linear_velocity_reaches_target() {
    for mode in [
        VelocityConstraintMode::Vector,
        VelocityConstraintMode::Line,
        VelocityConstraintMode::Plane,
    ] {
        let mut world = World::new();
        world.set_gravity(0.0).unwrap();
        let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
        let attachment = world.add_attachment(body, CFrame::IDENTITY).unwrap();
        let mover = LinearVelocity {
            velocity_constraint_mode: mode,
            vector_velocity: vec3(5.0, 0.0, 0.0),
            line_direction: Vector3::X_AXIS,
            line_velocity: 5.0,
            plane_velocity: vec3(5.0, 0.0, 0.0),
            ..LinearVelocity::default()
        };
        world.add_constraint(&ConstraintDesc::new(
            ConstraintKind::LinearVelocity(mover),
            Some(attachment),
            None,
        ));
        steps(&mut world, 240);
        let velocity = world.part(body).unwrap().assembly_linear_velocity();
        assert_close(velocity.x, 5.0, 0.01);
        assert_close(velocity.y, 0.0, 0.01);
        assert_close(velocity.z, 0.0, 0.01);
    }
}

#[test]
fn angular_velocity_vector_force_and_torque() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let attachment = world.add_attachment(body, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::AngularVelocity(AngularVelocity {
            angular_velocity: vec3(0.0, 2.0, 0.0),
            ..AngularVelocity::default()
        }),
        Some(attachment),
        None,
    ));
    steps(&mut world, 120);
    assert_close(
        world.part(body).unwrap().assembly_angular_velocity().y,
        2.0,
        0.01,
    );

    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let attachment = world.add_attachment(body, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::VectorForce(VectorForce {
            force: vec3(0.0, 5.6 * 10.0, 0.0),
            ..VectorForce::default()
        }),
        Some(attachment),
        None,
    ));
    world.step_worldsteps(1);
    assert_close(
        world.part(body).unwrap().assembly_linear_velocity().y,
        10.0 / 240.0,
        1e-3,
    );

    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let attachment = world.add_attachment(body, CFrame::IDENTITY).unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::Torque(rbx_physics::Torque {
            torque: vec3(0.0, 1.0, 0.0),
            ..rbx_physics::Torque::default()
        }),
        Some(attachment),
        None,
    ));
    world.step_worldsteps(1);
    assert!(world.part(body).unwrap().assembly_angular_velocity().y > 0.0);
}

#[test]
fn ball_socket_keeps_the_origins_together() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 3.0, 0.0)));
    let a0 = world
        .add_attachment(base, CFrame::new(0.0, 1.0, 0.0))
        .unwrap();
    let a1 = world
        .add_attachment(body, CFrame::new(0.0, -1.0, 0.0))
        .unwrap();
    world.add_constraint(&ConstraintDesc::new(
        ConstraintKind::BallSocket(BallSocket {
            limits_enabled: true,
            upper_angle: 10.0,
            ..BallSocket::default()
        }),
        Some(a0),
        Some(a1),
    ));
    world.set_assembly_angular_velocity(body, vec3(0.0, 0.0, 3.0));
    steps(&mut world, 240);
    let world_a = world
        .attachment(a0)
        .unwrap()
        .world_cframe(world.part(base).unwrap().cframe());
    let world_b = world
        .attachment(a1)
        .unwrap()
        .world_cframe(world.part(body).unwrap().cframe());
    assert_vec(world_a.position(), world_b.position(), 0.01);
    let tilt = world_a
        .right_vector()
        .angle(world_b.right_vector())
        .to_degrees();
    assert!(tilt <= 10.5, "tilt {tilt} degrees");
}

// ==== Determinism =======================================================

fn deterministic_scene() -> Vec<(CFrame, Vector3, Vector3)> {
    let mut world = World::new();
    world.add_part(&anchored(vec3(20.0, 1.0, 20.0), vec3(0.0, -0.5, 0.0)));
    let falling = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.13, 3.7, -0.21)));
    let spinner = world.add_part(&block(vec3(4.0, 2.0, 2.0), vec3(3.0, 4.0, 0.5)));
    world.set_fall_height_enabled(false);
    world.set_assembly_angular_velocity(spinner, vec3(0.0, 0.7, 0.0));
    let mut trace = Vec::new();
    for _ in 0..200 {
        world.step(1.0 / 60.0);
        for part in [falling, spinner] {
            let part = world.part(part).unwrap();
            trace.push((
                part.cframe(),
                part.assembly_linear_velocity(),
                part.assembly_angular_velocity(),
            ));
        }
    }
    trace
}

#[test]
fn simulation_is_bit_identical_for_the_same_inputs() {
    assert_eq!(deterministic_scene(), deterministic_scene());
}

#[test]
fn constraints_and_attachments_lifecycle() {
    let mut world = World::new();
    let base = world.add_part(&ghost(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 2.0, 0.0)));
    let a0 = world.add_attachment(base, CFrame::IDENTITY).unwrap();
    let a1 = world.add_attachment(body, CFrame::IDENTITY).unwrap();
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Rod(Rod::default()),
            Some(a0),
            Some(a1),
        ))
        .unwrap();
    assert!(world.constraint_active(id));
    world.set_constraint_enabled(id, false);
    assert!(!world.constraint_active(id));
    world.set_constraint_enabled(id, true);
    assert!(world.constraint_active(id));
    assert!(world.set_attachment_cframe(a1, CFrame::new(1.0, 0.0, 0.0)));
    assert_eq!(
        world.attachment(a1).unwrap().cframe(),
        CFrame::new(1.0, 0.0, 0.0)
    );
    world.remove_attachment(a1);
    assert!(!world.constraint_active(id));
    assert!(world.remove_constraint(id));
    assert!(world.constraint(id).is_none());

    let mut world = World::new();
    let part = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 0.0, 0.0)));
    let attachment = world.add_attachment(part, CFrame::IDENTITY).unwrap();
    let constraint = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Hinge(Hinge::default()),
            Some(attachment),
            None,
        ))
        .unwrap();
    assert!(!world.constraint_active(constraint), "missing second link");
    assert!(matches!(
        world.constraint(constraint).unwrap().kind(),
        ConstraintKind::Hinge(_)
    ));
    let _ = PhysicsError::NonFiniteValue;
}
