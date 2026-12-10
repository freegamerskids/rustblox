#![allow(clippy::excessive_precision)] // the spec's decimals are kept verbatim
#![allow(clippy::approx_constant)] // the spec's decimals are kept verbatim

//! The numeric test vectors of `docs/spec/physics.md`.
//!
//! Each test names the vector group and id it reproduces. Tolerances follow
//! section 4: `1e-5` relative for masses, `1e-4` absolute for positions,
//! normals and distances.

use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    CollisionGroupError, JointDesc, JointKind, Material, OverlapParams, PartDesc, PartId, PartKind,
    PartShape, PhysicalProperties, QueryError, QueryFilter, RaycastParams, RaycastResult, World,
    blended_elasticity, blended_friction, physical_size,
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

fn at(x: f32, y: f32, z: f32) -> CFrame {
    CFrame::new(x, y, z)
}

fn assert_rel(actual: f32, expected: f32, relative: f32) {
    assert!(
        (actual - expected).abs() <= relative * expected.abs() + 1e-12,
        "{actual} is not within {relative} of {expected}"
    );
}

fn assert_vec(actual: Vector3, expected: Vector3, tolerance: f32) {
    assert!(
        (actual - expected).magnitude() <= tolerance,
        "{actual:?} is not within {tolerance} of {expected:?}"
    );
}

fn assert_hit(
    hit: Option<RaycastResult>,
    instance: PartId,
    position: Vector3,
    normal: Vector3,
    distance: f32,
) {
    let hit = hit.expect("expected a hit");
    assert_eq!(hit.instance, instance);
    assert_vec(hit.position, position, 1e-4);
    assert_vec(hit.normal, normal, 1e-4);
    assert!(
        (hit.distance - distance).abs() <= 1e-4,
        "distance {} is not within 1e-4 of {distance}",
        hit.distance
    );
}

fn sorted(mut parts: Vec<PartId>) -> Vec<PartId> {
    parts.sort_unstable();
    parts
}

// ---------------------------------------------------------------------------
// 4.1 Volume, mass and physical properties
// ---------------------------------------------------------------------------

fn single(desc: PartDesc) -> (World, rbx_physics::PartId) {
    let mut world = World::new();
    let id = world.add_part(&desc);
    (world, id)
}

#[test]
fn m1_m3_block_mass_uses_material_density() {
    for (material, expected) in [
        (Material::Plastic, 5.6),
        (Material::Wood, 2.8),
        (Material::Metal, 62.8),
    ] {
        let (world, id) = single(PartDesc {
            material,
            ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
        });
        let part = world.part(id).expect("part exists");
        assert_rel(part.volume(), 8.0, 1e-6);
        assert_rel(part.mass(), expected, 1e-5);
    }
}

#[test]
fn m4_m6_ball_volume_uses_minimum_diameter() {
    for (size, volume, mass) in [
        (vec3(4.0, 4.0, 4.0), 33.510_321_638, 23.457_225_147),
        (vec3(4.0, 2.0, 6.0), 4.188_790_205, 2.932_153_143),
        (vec3(1.0, 1.0, 1.0), 0.523_598_776, 0.366_519_143),
    ] {
        let (world, id) = single(desc(PartShape::Ball, size, CFrame::IDENTITY));
        let part = world.part(id).expect("part exists");
        assert_rel(part.volume(), volume, 1e-5);
        assert_rel(part.mass(), mass, 1e-5);
    }
}

#[test]
fn m7_m8_cylinder_volume_uses_minimum_diameter() {
    for size in [vec3(4.0, 2.0, 2.0), vec3(4.0, 2.0, 6.0)] {
        let (world, id) = single(desc(PartShape::Cylinder, size, CFrame::IDENTITY));
        let part = world.part(id).expect("part exists");
        assert_rel(part.volume(), 12.566_370_614, 1e-5);
        assert_rel(part.mass(), 8.796_459_430, 1e-5);
    }
}

#[test]
fn m9_m10_wedge_volumes() {
    let (world, id) = single(desc(
        PartShape::Wedge,
        vec3(4.0, 2.0, 3.0),
        CFrame::IDENTITY,
    ));
    let part = world.part(id).expect("part exists");
    assert_rel(part.volume(), 12.0, 1e-6);
    assert_rel(part.mass(), 8.4, 1e-5);

    let (world, id) = single(desc(
        PartShape::CornerWedge,
        vec3(4.0, 2.0, 3.0),
        CFrame::IDENTITY,
    ));
    let part = world.part(id).expect("part exists");
    assert_rel(part.volume(), 8.0, 1e-6);
    assert_rel(part.mass(), 5.6, 1e-5);
}

#[test]
fn m11_custom_density_overrides_material() {
    let (world, id) = single(PartDesc {
        custom_physical_properties: Some(PhysicalProperties::new(2.5, 0.3, 0.5, 1.0, 1.0)),
        ..desc(PartShape::Block, vec3(2.0, 2.0, 2.0), CFrame::IDENTITY)
    });
    let part = world.part(id).expect("part exists");
    assert_rel(part.volume(), 8.0, 1e-6);
    assert_rel(part.mass(), 20.0, 1e-5);
    assert_rel(part.resolved_physical_properties().density, 2.5, 1e-6);
}

#[test]
fn m12_m13_physical_size_floor() {
    let (world, id) = single(desc(
        PartShape::Block,
        vec3(0.01, 0.01, 0.01),
        CFrame::IDENTITY,
    ));
    let part = world.part(id).expect("part exists");
    assert_eq!(part.physical_size(), vec3(0.05, 0.05, 0.05));
    assert_eq!(part.extents_size(), vec3(0.05, 0.05, 0.05));
    assert_rel(part.volume(), 0.000_125, 1e-5);
    assert_rel(part.mass(), 0.000_087_5, 1e-5);

    let (world, id) = single(desc(
        PartShape::Ball,
        vec3(1.0, 0.01, 1.0),
        CFrame::IDENTITY,
    ));
    let part = world.part(id).expect("part exists");
    assert_eq!(part.physical_size(), vec3(1.0, 0.05, 1.0));
    assert_rel(part.volume(), 0.000_065_450, 1e-4);
    assert_rel(part.mass(), 0.000_045_815, 1e-4);
}

#[test]
fn m14_m16_custom_properties_clamp() {
    let (world, id) = single(PartDesc {
        custom_physical_properties: Some(PhysicalProperties::new(0.0, 0.3, 0.5, 1.0, 1.0)),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    let part = world.part(id).expect("part exists");
    assert_rel(part.resolved_physical_properties().density, 0.000_1, 1e-5);
    assert_rel(part.mass(), 0.000_1, 1e-5);

    let (world, id) = single(PartDesc {
        custom_physical_properties: Some(PhysicalProperties::new(200.0, 0.3, 0.5, 1.0, 1.0)),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    assert_rel(world.part(id).expect("part exists").mass(), 100.0, 1e-5);

    let (world, id) = single(PartDesc {
        custom_physical_properties: Some(PhysicalProperties::new(1.0, -1.0, 2.0, -5.0, 1.0)),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    let resolved = world
        .part(id)
        .expect("part exists")
        .resolved_physical_properties();
    assert_rel(resolved.friction, 0.0, 1e-6);
    assert_rel(resolved.elasticity, 1.0, 1e-6);
    assert_rel(resolved.friction_weight, 0.0, 1e-6);
}

#[test]
fn m17_m18_wedge_centers_of_mass_are_local() {
    let (world, id) = single(desc(
        PartShape::Wedge,
        vec3(4.0, 2.0, 3.0),
        CFrame::IDENTITY,
    ));
    assert_vec(
        world.part(id).expect("part exists").center_of_mass(),
        vec3(0.0, -1.0 / 3.0, 0.5),
        1e-6,
    );
    let (world, id) = single(desc(
        PartShape::CornerWedge,
        vec3(4.0, 2.0, 3.0),
        CFrame::IDENTITY,
    ));
    assert_vec(
        world.part(id).expect("part exists").center_of_mass(),
        vec3(0.5, -0.5, 0.375),
        1e-6,
    );
}

#[test]
fn m19_m20_pair_blending() {
    let plastic = Material::Plastic.defaults();
    let ice = Material::Ice.defaults();
    assert_rel(blended_friction(&plastic, &ice), 0.09, 1e-6);
    assert_rel(blended_elasticity(&plastic, &ice), 0.325, 1e-6);

    let rubber = Material::Rubber.defaults();
    assert_rel(blended_friction(&rubber, &plastic), 1.2, 1e-6);
    assert_rel(blended_elasticity(&rubber, &plastic), 0.8, 1e-6);
}

// ---------------------------------------------------------------------------
// 4.2 Assemblies and root parts
// ---------------------------------------------------------------------------

fn weld(world: &mut World, first: PartId, second: PartId) -> rbx_physics::JointId {
    world
        .add_joint(&JointDesc::new(JointKind::WeldConstraint, first, second))
        .expect("both parts exist")
}

#[test]
fn a1_two_welded_blocks_share_mass_and_center() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(10.0, 0.0, 0.0),
    ));
    weld(&mut world, first, second);
    assert_rel(world.assembly_mass(first).expect("assembly"), 11.2, 1e-5);
    assert_rel(world.assembly_mass(second).expect("assembly"), 11.2, 1e-5);
    assert_eq!(world.assembly_root(first), Some(first));
    assert_eq!(world.assembly_root(second), Some(first));
    let first_center = world.assembly_center_of_mass(first).expect("assembly");
    let second_center = world.assembly_center_of_mass(second).expect("assembly");
    assert_vec(first_center, second_center, 1e-5);
    assert_vec(first_center, vec3(5.0, 0.0, 0.0), 1e-5);
}

#[test]
fn a2_a4_massless_contributions() {
    // A2: the non-root part is massless.
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, first, second);
    world.set_massless(second, true);
    assert_rel(world.assembly_mass(first).expect("assembly"), 5.6, 1e-5);
    assert_rel(world.part(second).expect("part").mass(), 5.6, 1e-5);

    // A3: both massless; the root still contributes.
    world.set_massless(first, true);
    assert_rel(world.assembly_mass(first).expect("assembly"), 5.6, 1e-5);

    // A4: the root is massless, the other part is not. The vector is "A1
    // with" this change, so A1 is observed first and its root is kept; both
    // parts then contribute.
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, first, second);
    assert_rel(world.assembly_mass(first).expect("assembly"), 11.2, 1e-5);
    assert_eq!(world.assembly_root(first), Some(first));
    world.set_massless(first, true);
    assert_eq!(world.assembly_root(first), Some(first));
    assert_rel(world.assembly_mass(first).expect("assembly"), 11.2, 1e-5);
}

#[test]
fn a5_assembly_center_of_mass_is_mass_weighted() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(-2.0, 0.0, 0.0),
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(2.0, 1.0, 2.0),
        at(1.0, 0.0, 0.0),
    ));
    weld(&mut world, first, second);
    assert_rel(world.assembly_mass(first).expect("assembly"), 8.4, 1e-5);
    assert_vec(
        world.assembly_center_of_mass(first).expect("assembly"),
        vec3(-1.0, 0.0, 0.0),
        1e-5,
    );
}

#[test]
fn a6_anchored_assembly_has_infinite_mass() {
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), at(0.0, 3.0, 0.0))
    });
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(5.0, 3.0, 0.0),
    ));
    weld(&mut world, first, second);
    assert!(world.assembly_mass(first).expect("assembly").is_infinite());
    assert_eq!(world.assembly_root(first), Some(first));
    assert_vec(
        world.assembly_center_of_mass(first).expect("assembly"),
        vec3(0.0, 3.0, 0.0),
        1e-5,
    );
    assert_eq!(
        world.part(second).expect("part").assembly_linear_velocity(),
        Vector3::ZERO
    );
}

#[test]
fn a7_lower_ref_wins_a_full_tie() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 2.0, 2.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 2.0, 2.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, first, second);
    assert_eq!(world.assembly_root(first), Some(first));
}

#[test]
fn a8_massless_part_is_not_root_when_another_is_not_massless() {
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        massless: true,
        ..desc(PartShape::Block, vec3(4.0, 2.0, 2.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 2.0, 2.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, first, second);
    assert_eq!(world.assembly_root(first), Some(second));
    assert_rel(world.assembly_mass(first).expect("assembly"), 11.2, 1e-5);
}

#[test]
fn a9_root_priority_beats_size() {
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        root_priority: 5,
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(10.0, 10.0, 10.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, first, second);
    assert_eq!(world.assembly_root(first), Some(first));
}

#[test]
fn a10_a11_name_and_seat_score_factors() {
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        name: "HumanoidRootPart".to_string(),
        ..desc(PartShape::Block, vec3(4.0, 2.0, 1.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(5.0, 2.0, 1.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, first, second);
    assert_eq!(world.assembly_root(first), Some(first));

    let mut world = World::new();
    let seat = world.add_part(&PartDesc {
        kind: PartKind::Seat,
        ..desc(PartShape::Block, vec3(3.0, 3.0, 1.0), CFrame::IDENTITY)
    });
    let bigger = world.add_part(&desc(
        PartShape::Block,
        vec3(5.0, 2.0, 1.0),
        CFrame::IDENTITY,
    ));
    weld(&mut world, seat, bigger);
    assert_eq!(world.assembly_root(seat), Some(seat));
}

#[test]
fn a12_a14_joint_activation_conflicts() {
    // A12: two anchored parts cannot be joined.
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
    });
    let joint = weld(&mut world, first, second);
    assert_eq!(world.joint_active(joint), Some(false));
    assert_eq!(world.assembly_root(first), Some(first));
    assert_eq!(world.assembly_root(second), Some(second));
    assert_eq!(
        world.assembly_of(first).expect("assembly").parts().to_vec(),
        vec![first]
    );

    // A13: anchoring the second member splits the assembly.
    let mut world = World::new();
    let first = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let joint = weld(&mut world, first, second);
    assert_eq!(world.joint_active(joint), Some(true));
    world.set_anchored(second, true);
    assert_eq!(world.joint_active(joint), Some(false));
    assert_eq!(world.assembly_root(first), Some(first));
    assert_eq!(world.assembly_root(second), Some(second));

    // A14: a second joint over the same pair is a cycle and stays inactive.
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let first_joint = weld(&mut world, first, second);
    let second_joint = weld(&mut world, first, second);
    assert_eq!(world.joint_active(first_joint), Some(true));
    assert_eq!(world.joint_active(second_joint), Some(false));
}

#[test]
fn a15_a17_anchored_joint_poses() {
    // A15: Weld.
    let mut world = World::new();
    let anchor = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
    });
    let free = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(5.0, 5.0, 5.0),
    ));
    world.add_joint(&JointDesc {
        c0: at(0.0, 2.0, 0.0),
        c1: at(0.0, 1.0, 0.0),
        ..JointDesc::new(JointKind::Weld, anchor, free)
    });
    world.assemblies();
    assert_vec(
        world.part(free).expect("part").cframe().position(),
        vec3(0.0, 1.0, 0.0),
        1e-5,
    );

    // A16: Motor6D without a C1 offset.
    let mut world = World::new();
    let anchor = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
    });
    let free = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    world.add_joint(&JointDesc {
        c0: at(0.0, 2.0, 0.0),
        transform: at(0.0, 0.0, 3.0),
        ..JointDesc::new(JointKind::Motor6D, anchor, free)
    });
    world.assemblies();
    assert_vec(
        world.part(free).expect("part").cframe().position(),
        vec3(0.0, 2.0, 3.0),
        1e-5,
    );

    // A17: Motor6D with a C1 offset.
    let mut world = World::new();
    let anchor = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(4.0, 1.0, 2.0), CFrame::IDENTITY)
    });
    let free = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    world.add_joint(&JointDesc {
        c0: at(0.0, 2.0, 0.0),
        c1: at(0.0, 1.0, 0.0),
        transform: at(0.0, 0.0, 3.0),
        ..JointDesc::new(JointKind::Motor6D, anchor, free)
    });
    world.assemblies();
    assert_vec(
        world.part(free).expect("part").cframe().position(),
        vec3(0.0, 1.0, 3.0),
        1e-5,
    );
}

#[test]
fn a18_a19_cframe_moves_the_assembly_but_position_does_not() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(0.0, 2.0, 0.0),
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(0.0, 5.0, 0.0),
    ));
    let joint = weld(&mut world, first, second);

    world.set_cframe(first, at(10.0, 2.0, 0.0));
    assert_vec(
        world.part(first).expect("part").cframe().position(),
        vec3(10.0, 2.0, 0.0),
        1e-5,
    );
    assert_vec(
        world.part(second).expect("part").cframe().position(),
        vec3(10.0, 5.0, 0.0),
        1e-5,
    );

    world.set_position(first, vec3(10.0, 3.0, 0.0));
    assert_vec(
        world.part(first).expect("part").cframe().position(),
        vec3(10.0, 3.0, 0.0),
        1e-5,
    );
    assert_vec(
        world.part(second).expect("part").cframe().position(),
        vec3(10.0, 5.0, 0.0),
        1e-5,
    );
    let recorded = world
        .joint(joint)
        .expect("joint")
        .recorded_offset()
        .position();
    assert_vec(recorded, vec3(0.0, 2.0, 0.0), 1e-5);
}

#[test]
fn a20_impulse_changes_the_whole_assembly_velocity() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(1.0, 0.0, 0.0),
    ));
    weld(&mut world, first, second);
    assert!(world.apply_impulse(first, vec3(0.0, 10.0, 0.0)));
    let expected = 10.0 / 11.2;
    assert_vec(
        world.part(first).expect("part").assembly_linear_velocity(),
        vec3(0.0, expected, 0.0),
        1e-5,
    );
    assert_vec(
        world.part(second).expect("part").assembly_linear_velocity(),
        vec3(0.0, expected, 0.0),
        1e-5,
    );
    assert_vec(
        world
            .part(second)
            .expect("part")
            .assembly_angular_velocity(),
        Vector3::ZERO,
        1e-6,
    );
}

// ---------------------------------------------------------------------------
// 4.4 Collision groups
// ---------------------------------------------------------------------------

#[test]
fn cg1_cg3_registry_basics() {
    let mut world = World::new();
    assert_eq!(
        world.collision_groups().max_groups(),
        32,
        "CG1: capacity counts Default"
    );
    assert!(world.is_collision_group_registered("Default"));
    assert!(world.register_collision_group("A").is_ok());
    assert!(world.register_collision_group("B").is_ok());
    assert!(world.collision_groups_are_collidable("A", "B"));
}

#[test]
fn cg4_cg5_cg10_cg13_registry_errors() {
    let mut world = World::new();
    assert_eq!(
        world.register_collision_group("Default"),
        Err(CollisionGroupError::ReservedName)
    );
    world.register_collision_group("A").expect("registered");
    assert_eq!(
        world.register_collision_group("A"),
        Err(CollisionGroupError::DuplicateName)
    );

    world.register_collision_group("B").expect("registered");
    world.rename_collision_group("A", "C").expect("rename");
    assert!(!world.is_collision_group_registered("A"));
    assert!(world.is_collision_group_registered("C"));

    world.unregister_collision_group("B").expect("unregister");
    assert_eq!(
        world.unregister_collision_group("Default"),
        Err(CollisionGroupError::ReservedName)
    );
    assert!(world.unregister_collision_group("Nope").is_ok());
}

#[test]
fn cg6_cg7_cg8_cg9_pair_state_and_unregistered_names() {
    let mut world = World::new();
    world.register_collision_group("A").expect("registered");
    world.register_collision_group("B").expect("registered");
    let first = world.add_part(&PartDesc {
        collision_group: "A".to_string(),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    let second = world.add_part(&PartDesc {
        collision_group: "B".to_string(),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), at(0.5, 0.0, 0.0))
    });
    assert!(world.can_collide_with(first, second));

    world
        .collision_groups_set_collidable("A", "B", false)
        .expect("both registered");
    assert!(!world.collision_groups_are_collidable("A", "B"));
    assert!(!world.collision_groups_are_collidable("B", "A"));
    assert!(!world.can_collide_with(first, second));

    world
        .collision_groups_set_collidable("A", "B", true)
        .expect("both registered");
    assert!(world.can_collide_with(first, second));

    assert!(world.collision_groups_are_collidable("A", "Nope"));
    assert_eq!(
        world.collision_groups_set_collidable("A", "Nope", false),
        Err(CollisionGroupError::UnregisteredGroup)
    );
}

#[test]
fn cg10_cg11_parts_keep_unregistered_names_and_behave_as_default() {
    let mut world = World::new();
    world.register_collision_group("A").expect("registered");
    world
        .collision_groups_set_collidable("A", "Default", false)
        .expect("both registered");
    let kept = world.add_part(&PartDesc {
        collision_group: "A".to_string(),
        ..desc(PartShape::Block, vec3(1.0, 1.0, 1.0), CFrame::IDENTITY)
    });
    let plain = world.add_part(&desc(
        PartShape::Block,
        vec3(1.0, 1.0, 1.0),
        at(0.5, 0.0, 0.0),
    ));
    assert!(!world.can_collide_with(kept, plain));

    world.rename_collision_group("A", "C").expect("rename");
    // The part still reads "A", which is now unregistered and acts like
    // Default; the renamed C row no longer applies to it.
    assert_eq!(world.part(kept).expect("part").collision_group(), "A");
    assert!(world.can_collide_with(kept, plain));
}

#[test]
fn cg14_capacity_is_full_after_31_custom_groups() {
    let mut world = World::new();
    for index in 0..31 {
        world
            .register_collision_group(&format!("Group{index}"))
            .expect("room for 31 custom groups");
    }
    assert_eq!(
        world.register_collision_group("Overflow"),
        Err(CollisionGroupError::TooManyGroups)
    );
}

#[test]
fn no_collision_constraint_filters_exactly_one_pair() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(1.0, 1.0, 1.0),
        CFrame::IDENTITY,
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(1.0, 1.0, 1.0),
        at(0.5, 0.0, 0.0),
    ));
    let exception = world
        .add_no_collision(first, second)
        .expect("both parts exist");
    assert!(!world.can_collide_with(first, second));
    assert!(world.set_no_collision_enabled(exception, false));
    assert!(world.can_collide_with(first, second));

    let third = world.add_part(&desc(
        PartShape::Block,
        vec3(1.0, 1.0, 1.0),
        at(0.75, 0.0, 0.0),
    ));
    world.set_no_collision_enabled(exception, true);
    assert!(!world.can_collide_with(first, second));
    assert!(world.can_collide_with(first, third));
}

// ---------------------------------------------------------------------------
// 4.8 Raycasts
// ---------------------------------------------------------------------------

fn single_part(shape: PartShape, size: Vector3, cframe: CFrame) -> (World, PartId) {
    single(desc(shape, size, cframe))
}

#[test]
fn r1_r5_block_raycasts() {
    let (world, block) = single_part(PartShape::Block, vec3(4.0, 2.0, 2.0), CFrame::IDENTITY);
    let params = RaycastParams::new();

    assert_hit(
        world
            .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), &params)
            .expect("valid query"),
        block,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
    assert_hit(
        world
            .raycast(vec3(-10.0, 0.0, 0.0), vec3(20.0, 0.0, 0.0), &params)
            .expect("valid query"),
        block,
        vec3(-2.0, 0.0, 0.0),
        vec3(-1.0, 0.0, 0.0),
        8.0,
    );
    assert!(
        world
            .raycast(vec3(3.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), &params)
            .expect("valid query")
            .is_none(),
        "R3: the ray misses"
    );
    assert!(
        world
            .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -5.0, 0.0), &params)
            .expect("valid query")
            .is_none(),
        "R4: the top face is farther than the cast length"
    );
    assert!(
        world
            .raycast(vec3(0.0, 0.0, 0.0), vec3(10.0, 0.0, 0.0), &params)
            .expect("valid query")
            .is_none(),
        "R5: an origin inside the part is an initial overlap"
    );
}

#[test]
fn r6_r7_ball_raycasts_use_the_minimum_diameter() {
    for size in [vec3(2.0, 2.0, 2.0), vec3(4.0, 2.0, 6.0)] {
        let (world, ball) = single_part(PartShape::Ball, size, CFrame::IDENTITY);
        assert_hit(
            world
                .raycast(
                    vec3(-5.0, 0.0, 0.0),
                    vec3(10.0, 0.0, 0.0),
                    &RaycastParams::new(),
                )
                .expect("valid query"),
            ball,
            vec3(-1.0, 0.0, 0.0),
            vec3(-1.0, 0.0, 0.0),
            4.0,
        );
    }
}

#[test]
fn r8_r11_cylinder_raycasts() {
    let (world, cylinder) = single_part(PartShape::Cylinder, vec3(4.0, 2.0, 2.0), CFrame::IDENTITY);
    let params = RaycastParams::new();
    assert_hit(
        world
            .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), &params)
            .expect("valid query"),
        cylinder,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
    assert_hit(
        world
            .raycast(vec3(-10.0, 0.0, 0.0), vec3(20.0, 0.0, 0.0), &params)
            .expect("valid query"),
        cylinder,
        vec3(-2.0, 0.0, 0.0),
        vec3(-1.0, 0.0, 0.0),
        8.0,
    );

    let (world, cylinder) = single_part(PartShape::Cylinder, vec3(4.0, 2.0, 6.0), CFrame::IDENTITY);
    assert_hit(
        world
            .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), &params)
            .expect("valid query"),
        cylinder,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );

    let (world, cylinder) = single_part(
        PartShape::Cylinder,
        vec3(4.0, 2.0, 2.0),
        CFrame::angles(0.0, 0.0, std::f32::consts::FRAC_PI_2),
    );
    assert_hit(
        world
            .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), &params)
            .expect("valid query"),
        cylinder,
        vec3(0.0, 2.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        8.0,
    );
}

#[test]
fn r12_rotated_block_raycast() {
    let (world, block) = single_part(
        PartShape::Block,
        vec3(4.0, 2.0, 2.0),
        CFrame::angles(0.0, std::f32::consts::FRAC_PI_2, 0.0),
    );
    assert_hit(
        world
            .raycast(
                vec3(10.0, 0.0, 0.0),
                vec3(-20.0, 0.0, 0.0),
                &RaycastParams::new(),
            )
            .expect("valid query"),
        block,
        vec3(1.0, 0.0, 0.0),
        vec3(1.0, 0.0, 0.0),
        9.0,
    );
}

#[test]
fn r13_r14_wedge_and_corner_wedge_raycasts() {
    let (world, wedge) = single_part(PartShape::Wedge, vec3(4.0, 2.0, 2.0), CFrame::IDENTITY);
    let slope = vec3(0.0, 1.0, -1.0).unit();
    assert_hit(
        world
            .raycast(
                vec3(0.0, 10.0, 0.0),
                vec3(0.0, -20.0, 0.0),
                &RaycastParams::new(),
            )
            .expect("valid query"),
        wedge,
        Vector3::ZERO,
        slope,
        10.0,
    );

    let (world, corner) = single_part(
        PartShape::CornerWedge,
        vec3(4.0, 2.0, 2.0),
        CFrame::IDENTITY,
    );
    assert_hit(
        world
            .raycast(
                vec3(0.8, 10.0, 0.2),
                vec3(0.0, -20.0, 0.0),
                &RaycastParams::new(),
            )
            .expect("valid query"),
        corner,
        vec3(0.8, 0.2, 0.2),
        slope,
        9.8,
    );
}

#[test]
fn r15_r16_ray_length_clamp_and_zero_direction() {
    let (world, block) = single_part(PartShape::Block, vec3(4.0, 2.0, 2.0), CFrame::IDENTITY);
    assert_hit(
        world
            .raycast(
                vec3(0.0, 10.0, 0.0),
                vec3(0.0, -20000.0, 0.0),
                &RaycastParams::new(),
            )
            .expect("valid query"),
        block,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
    assert!(
        world
            .raycast(vec3(0.0, 10.0, 0.0), Vector3::ZERO, &RaycastParams::new())
            .expect("valid query")
            .is_none()
    );
}

fn filter_world() -> (World, PartId, PartId) {
    let mut world = World::new();
    let near = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 2.0, 2.0),
        at(0.0, 4.0, 0.0),
    ));
    let far = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 2.0, 2.0),
        CFrame::IDENTITY,
    ));
    (world, near, far)
}

fn cast_filter(world: &World, params: &RaycastParams) -> Option<RaycastResult> {
    world
        .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), params)
        .expect("valid query")
}

#[test]
fn rf1_rf5_include_and_exclude_filters() {
    let (world, near, far) = filter_world();
    assert_hit(
        cast_filter(&world, &RaycastParams::new()),
        near,
        vec3(0.0, 5.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        5.0,
    );

    let mut params = RaycastParams::new();
    params.filter.exclude.push(near);
    assert_hit(
        cast_filter(&world, &params),
        far,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );

    let mut params = RaycastParams::new();
    params.filter.include = Some(vec![far]);
    assert_hit(
        cast_filter(&world, &params),
        far,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );

    let mut params = RaycastParams::new();
    params.filter.include = Some(Vec::new());
    assert!(cast_filter(&world, &params).is_none());

    let mut params = RaycastParams::new();
    params.filter.include = Some(vec![far]);
    params.filter.exclude.push(far);
    assert!(cast_filter(&world, &params).is_none());
}

#[test]
fn rf6_rf9_query_eligibility() {
    let (mut world, near, far) = filter_world();
    world.set_can_query(near, false);
    assert_hit(
        cast_filter(&world, &RaycastParams::new()),
        far,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );

    let mut params = RaycastParams::new();
    params.filter.respect_can_collide = true;
    assert_hit(
        cast_filter(&world, &params),
        near,
        vec3(0.0, 5.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        5.0,
    );

    let (mut world, near, far) = filter_world();
    world.set_can_collide(near, false);
    let mut params = RaycastParams::new();
    params.filter.respect_can_collide = true;
    assert_hit(
        cast_filter(&world, &params),
        far,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );

    let (mut world, near, _) = filter_world();
    world.set_can_query(near, false);
    let mut params = RaycastParams::new();
    params.filter.brute_force_all_slow = true;
    assert_hit(
        cast_filter(&world, &params),
        near,
        vec3(0.0, 5.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        5.0,
    );
}

#[test]
fn rf10_rf12_collision_group_filtering() {
    let (mut world, near, far) = filter_world();
    world.register_collision_group("Ghost").expect("registered");
    world
        .collision_groups_set_collidable("Ghost", "Default", false)
        .expect("both registered");
    world.set_collision_group(near, "Ghost");
    assert_hit(
        cast_filter(&world, &RaycastParams::new()),
        far,
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        9.0,
    );

    world
        .collision_groups_set_collidable("Ghost", "Default", true)
        .expect("both registered");
    assert_hit(
        cast_filter(&world, &RaycastParams::new()),
        near,
        vec3(0.0, 5.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        5.0,
    );

    world.set_collision_group(near, "Nope");
    assert_hit(
        cast_filter(&world, &RaycastParams::new()),
        near,
        vec3(0.0, 5.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        5.0,
    );
}

// ---------------------------------------------------------------------------
// 4.9 Shape casts
// ---------------------------------------------------------------------------

fn floor_world() -> (World, PartId) {
    let mut world = World::new();
    let floor = world.add_part(&PartDesc {
        anchored: true,
        ..desc(PartShape::Block, vec3(20.0, 1.0, 20.0), at(0.0, -0.5, 0.0))
    });
    (world, floor)
}

#[test]
fn c1_c3_blockcast_hits_floor_and_skips_initial_overlap() {
    let (world, floor) = floor_world();
    let params = RaycastParams::new();
    assert_hit(
        world
            .blockcast(
                at(0.0, 10.0, 0.0),
                vec3(2.0, 2.0, 2.0),
                vec3(0.0, -20.0, 0.0),
                &params,
            )
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
    assert!(
        world
            .blockcast(
                at(0.0, 0.5, 0.0),
                vec3(2.0, 2.0, 2.0),
                vec3(0.0, -20.0, 0.0),
                &params,
            )
            .expect("valid cast")
            .is_none(),
        "C2: an initially intersecting part is ignored"
    );
    assert_hit(
        world
            .blockcast(
                at(0.0, 1.5, 0.0),
                vec3(2.0, 2.0, 2.0),
                vec3(0.0, -20.0, 0.0),
                &params,
            )
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        0.5,
    );
}

#[test]
fn c4_growing_blockcast() {
    let (world, floor) = floor_world();
    let params = RaycastParams {
        size_gradient: 1.0,
        ..RaycastParams::new()
    };
    assert_hit(
        world
            .blockcast(
                at(0.0, 10.0, 0.0),
                vec3(2.0, 2.0, 2.0),
                vec3(0.0, -20.0, 0.0),
                &params,
            )
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        60.0 / 7.0,
    );
}

#[test]
fn c5_c6_c8_sphere_and_shape_casts() {
    let (mut world, floor) = floor_world();
    let params = RaycastParams::new();
    assert_hit(
        world
            .spherecast(vec3(0.0, 10.0, 0.0), 1.0, vec3(0.0, -20.0, 0.0), &params)
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
    assert_hit(
        world
            .spherecast(vec3(0.0, 10.0, 0.0), 2.0, vec3(0.0, -20.0, 0.0), &params)
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        8.0,
    );

    let ball = world.add_part(&desc(
        PartShape::Ball,
        vec3(2.0, 2.0, 2.0),
        at(0.0, 10.0, 0.0),
    ));
    assert_hit(
        world
            .shapecast(ball, vec3(0.0, -20.0, 0.0), &params, None, None)
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
}

#[test]
fn c7_raycast_margin_is_a_sphere_cast() {
    let (world, floor) = floor_world();
    let params = RaycastParams {
        margin: 1.0,
        ..RaycastParams::new()
    };
    assert_hit(
        world
            .raycast(vec3(0.0, 10.0, 0.0), vec3(0.0, -20.0, 0.0), &params)
            .expect("valid query"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
}

#[test]
fn c9_c10_c11_cast_limits() {
    let (world, floor) = floor_world();
    let params = RaycastParams::new();
    assert_eq!(
        world.blockcast(
            at(0.0, 10.0, 0.0),
            vec3(600.0, 2.0, 2.0),
            vec3(0.0, -20.0, 0.0),
            &params,
        ),
        Err(QueryError::CastSizeTooLarge)
    );
    assert_eq!(
        world.spherecast(vec3(0.0, 10.0, 0.0), 300.0, vec3(0.0, -20.0, 0.0), &params),
        Err(QueryError::CastRadiusTooLarge)
    );
    assert_hit(
        world
            .blockcast(
                at(0.0, 10.0, 0.0),
                vec3(2.0, 2.0, 2.0),
                vec3(0.0, -2000.0, 0.0),
                &params,
            )
            .expect("valid cast"),
        floor,
        Vector3::ZERO,
        vec3(0.0, 1.0, 0.0),
        9.0,
    );
}

// ---------------------------------------------------------------------------
// 4.10 Overlap queries
// ---------------------------------------------------------------------------

/// Builds the overlap world of section 4.10.
///
/// The spec's expected sets omit the query block `Q`, even though section
/// 3.11.1 would return it for a bounds query; the bounds vectors therefore
/// use the world without `Q`. `GetPartsInPart` vectors add it, because that
/// call requires the query part to belong to the world.
fn overlap_world(with_query_block: bool) -> (World, Vec<PartId>) {
    let mut world = World::new();
    if with_query_block {
        world.add_part(&desc(
            PartShape::Block,
            vec3(2.0, 2.0, 2.0),
            CFrame::IDENTITY,
        ));
    }
    let parts = vec![
        world.add_part(&desc(
            PartShape::Block,
            vec3(2.0, 2.0, 2.0),
            at(2.0, 0.0, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Block,
            vec3(2.0, 2.0, 2.0),
            at(2.001, 0.0, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Ball,
            vec3(4.0, 2.0, 6.0),
            at(2.5, 0.0, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Block,
            vec3(2.0, 2.0, 2.0),
            at(1.5, 0.0, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Block,
            vec3(2.0, 2.0, 2.0),
            at(0.0, 2.5, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Cylinder,
            vec3(4.0, 2.0, 2.0),
            at(0.0, 1.9, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Cylinder,
            vec3(4.0, 2.0, 2.0),
            at(0.0, 2.5, 0.0),
        )),
        world.add_part(&desc(
            PartShape::Block,
            vec3(2.0, 2.0, 2.0),
            at(4.5, 0.0, 0.0),
        )),
    ];
    (world, parts)
}

fn bounds_box(world: &World, params: &OverlapParams) -> Vec<PartId> {
    sorted(
        world
            .part_bounds_in_box(CFrame::IDENTITY, vec3(2.0, 2.0, 2.0), params)
            .expect("valid query"),
    )
}

#[test]
fn o1_o2_bounds_in_box_with_tolerance() {
    let (world, parts) = overlap_world(false);
    let params = OverlapParams::new();
    assert_eq!(
        bounds_box(&world, &params),
        vec![parts[0], parts[2], parts[3], parts[5]]
    );
    let tolerant = OverlapParams {
        tolerance: 0.01,
        ..OverlapParams::new()
    };
    assert_eq!(
        bounds_box(&world, &tolerant),
        vec![parts[0], parts[1], parts[2], parts[3], parts[5]]
    );
}

#[test]
fn o3_bounds_in_radius_uses_box_closest_points() {
    let (world, parts) = overlap_world(false);
    let results = sorted(
        world
            .part_bounds_in_radius(vec3(0.0, 0.0, 0.0), 2.0, &OverlapParams::new())
            .expect("valid query"),
    );
    assert_eq!(
        results,
        vec![
            parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], parts[6]
        ]
    );
}

#[test]
fn o4_o5_parts_in_part_and_max_parts() {
    let (world, parts) = overlap_world(true);
    let query_part = world.parts().next().expect("query block exists").id();
    let params = OverlapParams::new();
    assert_eq!(
        sorted(
            world
                .parts_in_part(query_part, &params)
                .expect("valid query")
        ),
        vec![parts[0], parts[3], parts[5]]
    );
    let limited = OverlapParams {
        max_parts: 2,
        ..OverlapParams::new()
    };
    assert_eq!(
        world
            .parts_in_part(query_part, &limited)
            .expect("valid query"),
        vec![parts[0], parts[3]]
    );
}

#[test]
fn o6_o9_query_eligibility() {
    let (mut world, parts) = overlap_world(false);
    world.set_can_query(parts[3], false);
    assert_eq!(
        bounds_box(&world, &OverlapParams::new()),
        vec![parts[0], parts[2], parts[5]]
    );

    let (mut world, parts) = overlap_world(false);
    world.set_can_query(parts[3], false);
    let respect = OverlapParams {
        filter: QueryFilter {
            respect_can_collide: true,
            ..QueryFilter::new()
        },
        ..OverlapParams::new()
    };
    assert_eq!(
        bounds_box(&world, &respect),
        vec![parts[0], parts[2], parts[3], parts[5]]
    );

    let (mut world, parts) = overlap_world(false);
    world.set_can_collide(parts[3], false);
    assert_eq!(
        bounds_box(&world, &respect),
        vec![parts[0], parts[2], parts[5]]
    );

    let (mut world, parts) = overlap_world(false);
    world.set_can_query(parts[3], false);
    let brute = OverlapParams {
        filter: QueryFilter {
            brute_force_all_slow: true,
            ..QueryFilter::new()
        },
        ..OverlapParams::new()
    };
    assert_eq!(
        bounds_box(&world, &brute),
        vec![parts[0], parts[2], parts[3], parts[5]]
    );
}

#[test]
fn o10_o14_include_exclude_and_groups() {
    let (world, parts) = overlap_world(false);
    let excluded = OverlapParams {
        filter: QueryFilter {
            exclude: vec![parts[0]],
            ..QueryFilter::new()
        },
        ..OverlapParams::new()
    };
    assert_eq!(
        bounds_box(&world, &excluded),
        vec![parts[2], parts[3], parts[5]]
    );
    let included = OverlapParams {
        filter: QueryFilter {
            include: Some(vec![parts[3]]),
            ..QueryFilter::new()
        },
        ..OverlapParams::new()
    };
    assert_eq!(bounds_box(&world, &included), vec![parts[3]]);
    let empty = OverlapParams {
        filter: QueryFilter {
            include: Some(Vec::new()),
            ..QueryFilter::new()
        },
        ..OverlapParams::new()
    };
    assert!(bounds_box(&world, &empty).is_empty());

    let (mut world, parts) = overlap_world(false);
    world.register_collision_group("Ghost").expect("registered");
    world
        .collision_groups_set_collidable("Ghost", "Default", false)
        .expect("both registered");
    world.set_collision_group(parts[0], "Ghost");
    assert_eq!(
        bounds_box(&world, &OverlapParams::new()),
        vec![parts[2], parts[3], parts[5]]
    );

    let (world, parts) = overlap_world(false);
    let unregistered = OverlapParams {
        filter: QueryFilter {
            collision_group: "Nope".to_string(),
            ..QueryFilter::new()
        },
        ..OverlapParams::new()
    };
    assert_eq!(
        bounds_box(&world, &unregistered),
        vec![parts[0], parts[2], parts[3], parts[5]]
    );
}

#[test]
fn o15_parts_in_part_tolerance() {
    let (world, parts) = overlap_world(true);
    let query_part = world.parts().next().expect("query block exists").id();
    let params = OverlapParams {
        tolerance: 0.05,
        ..OverlapParams::new()
    };
    assert_eq!(
        sorted(
            world
                .parts_in_part(query_part, &params)
                .expect("valid query")
        ),
        vec![parts[0], parts[1], parts[3], parts[5]]
    );
}

#[test]
fn o16_parts_in_part_requires_a_world_part() {
    let (world, _) = overlap_world(true);
    assert_eq!(
        world.parts_in_part(PartId::from_raw(99), &OverlapParams::new()),
        Err(QueryError::PartNotInWorld)
    );
}

#[test]
fn physical_size_helper_is_public() {
    assert_eq!(
        physical_size(vec3(0.001, 3000.0, 0.02)),
        vec3(0.05, 2048.0, 0.05)
    );
}

// ---------------------------------------------------------------------------
// Derived values not pinned by the vector tables
// ---------------------------------------------------------------------------

#[test]
fn assembly_inertia_uses_the_parallel_axis_theorem_and_skips_massless_parts() {
    let mut world = World::new();
    let first = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(-2.0, 0.0, 0.0),
    ));
    let second = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(2.0, 0.0, 0.0),
    ));
    weld(&mut world, first, second);
    let mass = 5.6_f32;
    let local = mass * (1.0 + 4.0) / 12.0;
    let moment_y = mass * (16.0 + 4.0) / 12.0 + mass * 4.0;
    let moment_z = mass * (16.0 + 1.0) / 12.0 + mass * 4.0;
    let inertia = world.assembly_inertia(first).expect("assembly");
    let diagonal = inertia.diagonal();
    assert_rel(diagonal.x, 2.0 * local, 1e-4);
    assert_rel(diagonal.y, 2.0 * moment_y, 1e-4);
    assert_rel(diagonal.z, 2.0 * moment_z, 1e-4);

    world.set_massless(second, true);
    let inertia = world.assembly_inertia(first).expect("assembly");
    let diagonal = inertia.diagonal();
    assert_rel(diagonal.x, local, 1e-4);
    assert_rel(diagonal.y, mass * (16.0 + 4.0) / 12.0, 1e-4);
    assert_rel(diagonal.z, mass * (16.0 + 1.0) / 12.0, 1e-4);
}

#[test]
fn removing_a_part_removes_its_joints_and_query_hits() {
    let mut world = World::new();
    let kept = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        CFrame::IDENTITY,
    ));
    let removed = world.add_part(&desc(
        PartShape::Block,
        vec3(4.0, 1.0, 2.0),
        at(0.0, 4.0, 0.0),
    ));
    let joint = weld(&mut world, kept, removed);
    assert_eq!(world.assembly_mass(kept), Some(11.2));
    assert!(world.remove_part(removed));
    assert!(world.joint(joint).is_none());
    assert_eq!(
        world.assembly_of(kept).expect("assembly").parts().to_vec(),
        vec![kept]
    );
    let hit = world
        .raycast(
            vec3(0.0, 10.0, 0.0),
            vec3(0.0, -20.0, 0.0),
            &RaycastParams::new(),
        )
        .expect("valid query")
        .expect("the kept block is hit");
    assert_eq!(
        hit.instance, kept,
        "the removed block no longer blocks the ray"
    );
}
