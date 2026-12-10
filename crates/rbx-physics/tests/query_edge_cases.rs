//! Query and collision edge cases that the spec's numeric vectors do not pin:
//! rotated casts, capsule geometry, rotated bounds queries and combined
//! collision filtering.

use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    CollisionShape, OverlapParams, PartDesc, PartId, PartShape, RaycastParams, World,
};

fn vec3(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn desc(shape: PartShape, size: Vector3, cframe: CFrame) -> PartDesc {
    PartDesc {
        shape,
        size,
        cframe,
        ..PartDesc::default()
    }
}

fn floor_world() -> (World, PartId) {
    let mut world = World::new();
    let floor = world.add_part(&PartDesc {
        anchored: true,
        ..desc(
            PartShape::Block,
            vec3(20.0, 1.0, 20.0),
            CFrame::new(0.0, -0.5, 0.0),
        )
    });
    (world, floor)
}

#[test]
fn rotated_blockcast_lands_on_its_corner() {
    let (world, floor) = floor_world();
    let rotated =
        CFrame::new(0.0, 10.0, 0.0) * CFrame::angles(0.0, 0.0, std::f32::consts::FRAC_PI_4);
    let hit = world
        .blockcast(
            rotated,
            vec3(2.0, 2.0, 2.0),
            vec3(0.0, -20.0, 0.0),
            &RaycastParams::new(),
        )
        .expect("valid cast")
        .expect("the rotated box reaches the floor");
    assert_eq!(hit.instance, floor);
    // The lowest point of the rotated box is the half diagonal below its centre.
    let expected = 10.0 - 2.0_f32.sqrt();
    assert!(
        (hit.distance - expected).abs() <= 1e-3,
        "{} != {expected}",
        hit.distance
    );
    assert!((hit.position - Vector3::ZERO).magnitude() <= 1e-3);
    assert!(hit.normal.dot(Vector3::Y_AXIS) > 0.999);
}

#[test]
fn capsule_raycast_and_shapecast() {
    let mut world = World::new();
    world.add_part(&PartDesc {
        anchored: true,
        ..desc(
            PartShape::Block,
            vec3(20.0, 1.0, 20.0),
            CFrame::new(0.0, -0.5, 0.0),
        )
    });
    let capsule = world.add_part(&desc(
        PartShape::Capsule,
        vec3(4.0, 1.0, 1.0),
        CFrame::new(0.0, 5.0, 0.0),
    ));
    let ray = world
        .raycast(
            vec3(0.0, 10.0, 0.0),
            vec3(0.0, -20.0, 0.0),
            &RaycastParams::new(),
        )
        .expect("valid query")
        .expect("the capsule is hit");
    // The capsule's top cap is half its diameter above its centre.
    assert!((ray.distance - 4.5).abs() <= 1e-3, "{}", ray.distance);

    let shapecast = world
        .shapecast(
            capsule,
            vec3(0.0, -20.0, 0.0),
            &RaycastParams::new(),
            None,
            None,
        )
        .expect("valid cast")
        .expect("the capsule reaches the floor");
    assert!(
        (shapecast.distance - 4.5).abs() <= 1e-3,
        "{}",
        shapecast.distance
    );
    assert!((shapecast.position - Vector3::ZERO).magnitude() <= 1e-3);
}

#[test]
fn rotated_bounds_box_query_uses_the_oriented_box() {
    let mut world = World::new();
    let near = world.add_part(&desc(
        PartShape::Block,
        vec3(2.0, 2.0, 2.0),
        CFrame::new(2.0, 0.0, 0.0),
    ));
    let far = world.add_part(&desc(
        PartShape::Block,
        vec3(2.0, 2.0, 2.0),
        CFrame::new(4.0, 0.0, 0.0),
    ));
    let query = CFrame::angles(0.0, 0.0, std::f32::consts::FRAC_PI_4);
    let results = world
        .part_bounds_in_box(query, vec3(2.0, 2.0, 2.0), &OverlapParams::new())
        .expect("valid query");
    // The rotated box reaches sqrt(2) on X, enough for the box at x = 2 but
    // not for the one at x = 4.
    assert_eq!(results, vec![near]);

    world.set_cframe(far, CFrame::new(2.4, 0.0, 0.0));
    let results = world
        .part_bounds_in_box(query, vec3(2.0, 2.0, 2.0), &OverlapParams::new())
        .expect("valid query");
    assert_eq!(results, vec![near, far]);
}

#[test]
fn collision_groups_and_no_collision_combine() {
    let mut world = World::new();
    world.register_collision_group("A").expect("registered");
    let first = world.add_part(&PartDesc {
        collision_group: "A".to_string(),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(1.0, 1.0, 1.0),
        CFrame::new(0.5, 0.0, 0.0),
    ));
    let third = world.add_part(&desc(
        PartShape::Block,
        vec3(1.0, 1.0, 1.0),
        CFrame::new(1.5, 0.0, 0.0),
    ));
    assert!(world.can_collide_with(first, second));
    let exception = world
        .add_no_collision(first, second)
        .expect("both parts exist");
    assert!(!world.can_collide_with(first, second));
    assert!(world.can_collide_with(first, third));
    assert!(world.can_collide_with(second, third));

    assert!(world.set_no_collision_enabled(exception, false));
    assert!(world.can_collide_with(first, second));
    world
        .collision_groups_set_collidable("A", "Default", false)
        .expect("both registered");
    assert!(!world.can_collide_with(first, second));
    assert!(!world.can_collide_with(first, third));
    assert!(world.can_collide_with(second, third));

    // The collidability matrix does not affect exact-shape queries.
    let overlaps = world
        .parts_in_part(first, &OverlapParams::new())
        .expect("valid query");
    // The exact-shape query ignores the collision matrix and the exception.
    assert_eq!(overlaps, vec![second]);
}

#[test]
fn exact_overlap_reports_wedge_and_capsule_contact() {
    let mut world = World::new();
    let wedge = world.add_part(&desc(
        PartShape::Wedge,
        vec3(4.0, 2.0, 2.0),
        CFrame::IDENTITY,
    ));
    let capsule = world.add_part(&desc(
        PartShape::Capsule,
        vec3(2.0, 2.0, 2.0),
        CFrame::new(0.0, 0.5, 0.0),
    ));
    assert_eq!(
        world
            .parts_in_part(wedge, &OverlapParams::new())
            .expect("valid query"),
        vec![capsule]
    );
    let shape = CollisionShape::new(CFrame::IDENTITY, vec3(4.0, 2.0, 2.0), PartShape::Wedge);
    assert!(shape.contains_point_strict(vec3(0.0, -0.5, 0.5)));
    assert!(!shape.contains_point_strict(vec3(0.0, 0.5, -0.5)));
}
