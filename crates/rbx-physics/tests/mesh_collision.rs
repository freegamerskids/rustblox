//! The mesh collision vectors of `docs/spec/physics.md` 4.11.
//!
//! Every test advances the world with a deterministic worldstep count and
//! uses the exact geometry built by `PartCollision`.

use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    CollisionFidelity, PartCollision, PartDesc, PartId, PartShape, PhysicalProperties,
    RaycastParams, World,
};

fn vec3(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn tetrahedron() -> (Vec<Vector3>, Vec<u32>) {
    let vertices = vec![
        vec3(0.0, 0.0, 0.0),
        vec3(1.0, 0.0, 0.0),
        vec3(0.0, 1.0, 0.0),
        vec3(0.0, 0.0, 1.0),
    ];
    let indices = vec![0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3];
    (vertices, indices)
}

/// A square pyramid with a 2x2 base and height 1 in part-local studs.
///
/// The unit-box mesh is authored for `Size = (2,1,2)`, so the base sits at
/// local `y = -0.5` and the apex at `y = 0.5`.
fn pyramid_unit_mesh() -> (Vec<Vector3>, Vec<u32>) {
    let vertices = vec![
        vec3(-0.5, -0.5, -0.5),
        vec3(0.5, -0.5, -0.5),
        vec3(0.5, -0.5, 0.5),
        vec3(-0.5, -0.5, 0.5),
        vec3(0.0, 0.5, 0.0),
    ];
    let indices = vec![
        0, 1, 2, 0, 2, 3, // base
        0, 4, 1, 1, 4, 2, 2, 4, 3, 3, 4, 0, // sides
    ];
    (vertices, indices)
}

/// The L prism of the spec: outline `(0,0)`..`(2,2)` extruded over `z`.
fn l_prism_unit_mesh() -> (Vec<Vector3>, Vec<u32>) {
    let outline = [
        (-0.5_f32, -0.5_f32),
        (0.5, -0.5),
        (0.5, 0.0),
        (0.0, 0.0),
        (0.0, 0.5),
        (-0.5, 0.5),
    ];
    let mut vertices = Vec::new();
    for (x, y) in outline {
        vertices.push(vec3(x, y, -0.5));
    }
    for (x, y) in outline {
        vertices.push(vec3(x, y, 0.5));
    }
    let mut indices = Vec::new();
    // Bottom, outward -Z: the reversed outline.
    for corner in 1..outline.len() - 1 {
        indices.extend([0, corner as u32 + 1, corner as u32]);
    }
    // Top, outward +Z.
    let top = outline.len() as u32;
    for corner in 1..outline.len() - 1 {
        indices.extend([top, top + corner as u32, top + corner as u32 + 1]);
    }
    // Side walls, outward for the counter-clockwise outline.
    for corner in 0..outline.len() {
        let next = (corner + 1) % outline.len();
        let (a, b) = (corner as u32, next as u32);
        let (c, d) = (top + a, top + b);
        indices.extend([a, b, d, a, d, c]);
    }
    (vertices, indices)
}

fn mesh_part(
    positions: &[Vector3],
    indices: &[u32],
    size: Vector3,
    fidelity: CollisionFidelity,
    at: Vector3,
) -> PartDesc {
    let collision = PartCollision::from_unit_mesh(positions, indices, size, fidelity)
        .expect("the collision body is valid");
    PartDesc {
        shape: PartShape::Block,
        cframe: CFrame::from_position(at),
        size,
        collision: Some(std::sync::Arc::new(collision)),
        ..PartDesc::default()
    }
}

fn inelastic(desc: PartDesc) -> PartDesc {
    PartDesc {
        custom_physical_properties: Some(PhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
        }),
        ..desc
    }
}

fn floor() -> PartDesc {
    inelastic(PartDesc {
        shape: PartShape::Block,
        size: vec3(100.0, 1.0, 100.0),
        cframe: CFrame::from_position(vec3(0.0, -0.5, 0.0)),
        anchored: true,
        ..PartDesc::default()
    })
}

fn steps(world: &mut World, count: u32) {
    let mut remaining = count;
    while remaining > 0 {
        let chunk = remaining.min(16);
        world.step_worldsteps(chunk);
        remaining -= chunk;
    }
}

#[test]
fn hull_volume_mass_and_centre_match_the_tetrahedron() {
    let (vertices, indices) = tetrahedron();
    let mut world = World::new();
    let part = world.add_part(&inelastic(mesh_part(
        &vertices,
        &indices,
        vec3(1.0, 1.0, 1.0),
        CollisionFidelity::Hull,
        Vector3::ZERO,
    )));
    let part = world.part(part).expect("the part is mirrored");
    assert!((part.volume() - 1.0 / 6.0).abs() <= 1e-6);
    assert!((part.mass() - 0.7 / 6.0).abs() <= 1e-6);
    assert!((part.center_of_mass() - vec3(0.25, 0.25, 0.25)).magnitude() <= 1e-5);
}

#[test]
fn hull_raycast_reports_the_face_normal() {
    let (vertices, indices) = tetrahedron();
    let mut world = World::new();
    world.add_part(&mesh_part(
        &vertices,
        &indices,
        vec3(1.0, 1.0, 1.0),
        CollisionFidelity::Hull,
        Vector3::ZERO,
    ));
    let hit = world
        .raycast(
            vec3(0.2, 10.0, 0.2),
            vec3(0.0, -20.0, 0.0),
            &RaycastParams::new(),
        )
        .expect("the query is valid")
        .expect("the ray hits the slanted face");
    assert!((hit.distance - 9.4).abs() <= 1e-4, "{}", hit.distance);
    assert!((hit.position - vec3(0.2, 0.6, 0.2)).magnitude() <= 1e-4);
    let expected = vec3(1.0, 1.0, 1.0).unit();
    assert!((hit.normal - expected).magnitude() <= 1e-4);
}

#[test]
fn hull_mesh_part_rests_on_the_baseplate_at_its_lowest_point() {
    let (vertices, indices) = pyramid_unit_mesh();
    let mut world = World::new();
    let floor = world.add_part(&floor());
    let part = world.add_part(&inelastic(mesh_part(
        &vertices,
        &indices,
        vec3(2.0, 1.0, 2.0),
        CollisionFidelity::Hull,
        vec3(0.0, 3.0, 0.0),
    )));
    steps(&mut world, 480);
    assert!(world.get_touching_parts(part).contains(&floor));
    let frame = world.part(part).expect("the part is alive").cframe();
    let lowest = frame * vec3(0.0, -0.5, 0.0);
    assert!(
        (lowest.y - 0.0).abs() <= 0.05,
        "the hull's lowest point is {lowest:?}"
    );
    assert!(
        (frame.y() - 0.5).abs() <= 0.05,
        "the part frame is {frame:?}"
    );
}

#[test]
fn box_fidelity_matches_the_primitive_box() {
    let (vertices, indices) = tetrahedron();
    let collision = PartCollision::from_unit_mesh(
        &vertices,
        &indices,
        vec3(4.0, 2.0, 3.0),
        CollisionFidelity::Box,
    )
    .expect("the box body is valid");
    let mut world = World::new();
    let block = world.add_part(&inelastic(PartDesc {
        shape: PartShape::Block,
        size: vec3(4.0, 2.0, 3.0),
        ..PartDesc::default()
    }));
    let mesh = world.add_part(&inelastic(PartDesc {
        shape: PartShape::Block,
        size: vec3(4.0, 2.0, 3.0),
        collision: Some(std::sync::Arc::new(collision)),
        ..PartDesc::default()
    }));
    let block = world.part(block).expect("block");
    let mesh = world.part(mesh).expect("mesh");
    assert!((mesh.volume() - 24.0).abs() <= 1e-4);
    assert!((mesh.mass() - block.mass()).abs() <= 1e-4);
    for row in 0..3 {
        for column in 0..3 {
            assert!(
                (mesh.inertia().at(row, column) - block.inertia().at(row, column)).abs() <= 1e-4
            );
        }
    }
    let hit = world
        .raycast(
            vec3(1.9, 10.0, 0.9),
            vec3(0.0, -20.0, 0.0),
            &RaycastParams::new(),
        )
        .expect("valid")
        .expect("the box top face is hit");
    assert!((hit.distance - 9.0).abs() <= 1e-4);
    assert!((hit.normal - Vector3::Y_AXIS).magnitude() <= 1e-4);
}

#[test]
fn l_prism_hull_and_decomposition_volumes() {
    let (vertices, indices) = l_prism_unit_mesh();
    let mut world = World::new();
    let hull = world.add_part(&inelastic(mesh_part(
        &vertices,
        &indices,
        vec3(2.0, 2.0, 1.0),
        CollisionFidelity::Hull,
        Vector3::ZERO,
    )));
    let default = world.add_part(&inelastic(mesh_part(
        &vertices,
        &indices,
        vec3(2.0, 2.0, 1.0),
        CollisionFidelity::Default,
        Vector3::ZERO,
    )));
    let precise = world.add_part(&inelastic(mesh_part(
        &vertices,
        &indices,
        vec3(2.0, 2.0, 1.0),
        CollisionFidelity::PreciseConvexDecomposition,
        vec3(0.0, 10.0, 0.0),
    )));
    let hull = world.part(hull).expect("hull");
    assert!((hull.volume() - 3.5).abs() <= 1e-4, "{}", hull.volume());
    let default = world.part(default).expect("default");
    assert!(
        (3.0..=3.5).contains(&default.volume()),
        "default volume {}",
        default.volume()
    );
    let default_pieces = default.collision().expect("body").hulls().len();
    assert!((2..=8).contains(&default_pieces), "{default_pieces}");
    let precise = world.part(precise).expect("precise");
    assert!(
        (3.0..=3.6).contains(&precise.volume()),
        "precise volume {}",
        precise.volume()
    );
    let precise_pieces = precise.collision().expect("body").hulls().len();
    assert!((2..=32).contains(&precise_pieces), "{precise_pieces}");
}

#[test]
fn precise_rays_pass_through_the_concave_missing_quadrant() {
    let (vertices, indices) = l_prism_unit_mesh();
    let mut world = World::new();
    for (fidelity, expected) in [
        (CollisionFidelity::Hull, true),
        (CollisionFidelity::PreciseConvexDecomposition, false),
    ] {
        let part = world.add_part(&mesh_part(
            &vertices,
            &indices,
            vec3(2.0, 2.0, 1.0),
            fidelity,
            Vector3::ZERO,
        ));
        let hit = world
            .raycast(
                vec3(0.1, 0.1, 10.0),
                vec3(0.0, 0.0, -20.0),
                &RaycastParams::new(),
            )
            .expect("valid");
        match (expected, hit) {
            (true, Some(hit)) => {
                assert!((hit.distance - 9.5).abs() <= 1e-4, "{}", hit.distance);
                assert!((hit.normal - Vector3::Z_AXIS).magnitude() <= 1e-4);
            }
            (false, None) => {}
            (_, other) => panic!("unexpected ray result for {:?}: {other:?}", fidelity),
        }
        world.remove_part(part);
    }
}

#[test]
fn massless_hull_is_excluded_from_the_assembly_mass() {
    let (vertices, indices) = tetrahedron();
    let mut world = World::new();
    let block = world.add_part(&inelastic(PartDesc {
        shape: PartShape::Block,
        size: vec3(2.0, 2.0, 2.0),
        cframe: CFrame::from_position(vec3(0.0, 0.0, 0.0)),
        ..PartDesc::default()
    }));
    let mut desc = inelastic(mesh_part(
        &vertices,
        &indices,
        vec3(1.0, 1.0, 1.0),
        CollisionFidelity::Hull,
        vec3(4.0, 0.0, 0.0),
    ));
    desc.massless = true;
    let hull = world.add_part(&desc);
    world.add_joint(&rbx_physics::JointDesc::new(
        rbx_physics::JointKind::Weld,
        block,
        hull,
    ));
    let mass = world.assembly_mass(block).expect("the assembly has a mass");
    assert!((mass - 5.6).abs() <= 1e-4, "{mass}");
    assert!((world.part(hull).unwrap().mass() - 0.7 / 6.0).abs() <= 1e-6);
    let _: PartId = hull;
}
