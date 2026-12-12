//! The constraint impulse accessor behind `Constraint:GetDebugAppliedForce`
//! and `Constraint:GetDebugAppliedTorque`.
//!
//! The tests pin the observable relation: the accessor reports the impulse the
//! solver actually applied to `Attachment0`'s assembly (`bodyId = 0`) and to
//! `Attachment1`'s assembly (`bodyId = 1`) during the latest worldstep, in
//! world space, divided by the worldstep duration. They are deterministic and
//! step exact worldsteps.

use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    ConstraintDesc, ConstraintKind, PartDesc, PartId, PartShape, Rope, Spring, Torque, VectorForce,
    World,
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

fn assert_vec(actual: Vector3, expected: Vector3, tolerance: f32) {
    assert!(
        (actual - expected).magnitude() <= tolerance,
        "expected {expected:?}, got {actual:?}"
    );
}

/// An anchored base and one free body joined by a constraint.
fn pair_world(
    kind: ConstraintKind,
    base_at: Vector3,
    body_at: Vector3,
    base_attachment: Vector3,
    body_attachment: Vector3,
) -> (World, PartId, PartId, rbx_physics::ConstraintId) {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let base = world.add_part(&ghost(vec3(1.0, 1.0, 1.0), base_at));
    let body = world.add_part(&block(vec3(1.0, 1.0, 1.0), body_at));
    let a0 = world.add_attachment(base, CFrame::from_position(base_attachment));
    let a1 = world.add_attachment(body, CFrame::from_position(body_attachment));
    let id = world
        .add_constraint(&ConstraintDesc::new(kind, a0, a1))
        .unwrap();
    (world, base, body, id)
}

#[test]
fn a_free_body_reports_no_constraint_impulse() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(1.0, 1.0, 1.0), vec3(0.0, 5.0, 0.0)));
    world.step_worldsteps(1);
    assert!(world.part(body).is_some());
    let id = rbx_physics::ConstraintId::from_raw(0);
    assert!(world.constraint_impulse(id).is_none());
}

#[test]
fn a_disabled_constraint_records_nothing() {
    let (mut world, _, _, id) = pair_world(
        ConstraintKind::Spring(Spring::default()),
        vec3(0.0, 0.0, 0.0),
        vec3(0.0, 7.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, -1.0, 0.0),
    );
    world.set_constraint_enabled(id, false);
    world.step_worldsteps(1);
    assert!(world.constraint_impulse(id).is_none());
}

#[test]
fn a_vector_force_records_its_force_and_no_torque_at_the_centre_of_mass() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 20.0, 0.0)));
    let attachment = world.add_attachment(body, CFrame::IDENTITY);
    let force = vec3(0.0, 12.0, -4.0);
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::VectorForce(VectorForce {
                force,
                apply_at_center_of_mass: true,
                ..VectorForce::default()
            }),
            attachment,
            None,
        ))
        .unwrap();
    world.step_worldsteps(1);
    let impulse = world.constraint_impulse(id).expect("the force ran");
    assert!(impulse.delta > 0.0);
    assert_vec(impulse.force(false), force, 1e-3);
    assert_vec(impulse.force(true), Vector3::ZERO, 1e-6);
    assert_vec(impulse.torque(false), Vector3::ZERO, 1e-4);
}

#[test]
fn a_torque_mover_records_an_angular_impulse() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 20.0, 0.0)));
    let attachment = world.add_attachment(body, CFrame::IDENTITY);
    let torque = vec3(0.0, 0.0, 25.0);
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Torque(Torque {
                torque,
                ..Torque::default()
            }),
            attachment,
            None,
        ))
        .unwrap();
    world.step_worldsteps(1);
    let impulse = world.constraint_impulse(id).expect("the torque ran");
    assert_vec(impulse.torque(false), torque, 1e-3);
    assert_vec(impulse.force(false), Vector3::ZERO, 1e-4);
}

#[test]
fn a_stretched_spring_pulls_the_two_assemblies_together() {
    // The base attachment sits one stud above the anchored base at the
    // origin; the body attachment sits one stud below the body at y = 7, so
    // the springs are 5 studs apart. A free length of 2 stretches the spring,
    // which pulls the assemblies together: up on the base, down on the body.
    let (mut world, _, _, id) = pair_world(
        ConstraintKind::Spring(Spring {
            free_length: 2.0,
            stiffness: 100.0,
            damping: 0.0,
            max_force: f32::INFINITY,
            ..Spring::default()
        }),
        vec3(0.0, 0.0, 0.0),
        vec3(0.0, 7.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, -1.0, 0.0),
    );
    world.step_worldsteps(1);
    let impulse = world.constraint_impulse(id).expect("the spring ran");
    let on_base = impulse.force(false);
    let on_body = impulse.force(true);
    assert!(
        on_base.y > 0.0 && on_base.x.abs() < 1e-3 && on_base.z.abs() < 1e-3,
        "the spring pulls the base up along +Y, got {on_base:?}"
    );
    assert!(
        on_body.y < 0.0 && on_body.x.abs() < 1e-3 && on_body.z.abs() < 1e-3,
        "the spring pulls the body down along -Y, got {on_body:?}"
    );
    assert!(
        (on_base.y - 300.0).abs() < 1.0,
        "a 3-stud stretch at stiffness 100 applies 300 units of force, got {}",
        on_base.y
    );
    assert!(
        (on_base.y + on_body.y).abs() < 1e-3,
        "the recorded forces are equal and opposite"
    );
}

#[test]
fn a_taut_rope_records_a_pulling_impulse_along_its_line() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let base = world.add_part(&ghost(vec3(1.0, 1.0, 1.0), vec3(0.0, 0.0, 0.0)));
    let body = world.add_part(&block(vec3(1.0, 1.0, 1.0), vec3(0.0, 4.0, 0.0)));
    let a0 = world.add_attachment(base, CFrame::IDENTITY);
    let a1 = world.add_attachment(body, CFrame::IDENTITY);
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::Rope(Rope {
                length: 3.0,
                ..Rope::default()
            }),
            a0,
            a1,
        ))
        .unwrap();
    // The body moves directly away from the base; the rope is already beyond
    // its length, so the velocity solve pulls it back along -Y.
    world.set_assembly_linear_velocity(body, vec3(0.0, 2.0, 0.0));
    world.step_worldsteps(1);
    let impulse = world.constraint_impulse(id).expect("the rope ran");
    let on_body = impulse.force(true);
    let on_base = impulse.force(false);
    assert!(
        on_body.y < -1.0,
        "the rope pulls the body back, got {on_body:?}"
    );
    assert!(
        on_base.y > 1.0,
        "the rope pulls the base forward, got {on_base:?}"
    );
    assert!((on_body.y + on_base.y).abs() < 1e-2);
    assert!(on_body.x.abs() < 1e-3 && on_body.z.abs() < 1e-3);
}

#[test]
fn the_record_covers_the_latest_worldstep_only() {
    let mut world = World::new();
    world.set_gravity(0.0).unwrap();
    let body = world.add_part(&block(vec3(2.0, 2.0, 2.0), vec3(0.0, 20.0, 0.0)));
    let attachment = world.add_attachment(body, CFrame::IDENTITY);
    let id = world
        .add_constraint(&ConstraintDesc::new(
            ConstraintKind::VectorForce(VectorForce {
                force: vec3(0.0, 10.0, 0.0),
                apply_at_center_of_mass: true,
                ..VectorForce::default()
            }),
            attachment,
            None,
        ))
        .unwrap();
    world.step_worldsteps(1);
    assert!((world.constraint_impulse(id).unwrap().force(false).y - 10.0).abs() < 1e-3);
    // A worldstep with the force switched off overwrites the record.
    *world.constraint_mut(id).unwrap().kind_mut() =
        ConstraintKind::VectorForce(VectorForce::default());
    world.step_worldsteps(1);
    let impulse = world.constraint_impulse(id).expect("still prepared");
    assert_vec(impulse.force(false), Vector3::ZERO, 1e-6);
}
