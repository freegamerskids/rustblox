//! The inverse-kinematics solver behind the `IKControl` script API.
//!
//! The tests pin the documented behaviour of `docs/spec/physics.md` section
//! 3.12: a fixed chain converges to a reachable target within the published
//! tolerance, segment lengths do not change, an unreachable target reports its
//! remaining error instead of producing a non-finite pose, `Weight` blends the
//! solved pose with the input pose, `Pole` chooses the bend side and `LookAt`
//! points the effector's look axis at the target. Every case is deterministic:
//! solving the same request twice yields exactly the same frames.

use rbx_math::{CFrame, Vector3};
use rbx_physics::{IK_TOLERANCE, IkKind, IkRequest, solve_ik};

fn vec3(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn frame(x: f32, y: f32, z: f32) -> CFrame {
    CFrame::from_position(vec3(x, y, z))
}

fn assert_near(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

fn assert_vec_near(actual: Vector3, expected: Vector3, tolerance: f32) {
    assert!(
        (actual - expected).magnitude() <= tolerance,
        "expected {expected:?}, got {actual:?}"
    );
}

/// A straight two-segment chain along +Y: root, elbow and tip 2 studs apart.
fn straight_chain() -> Vec<CFrame> {
    vec![
        frame(0.0, 0.0, 0.0),
        frame(0.0, 2.0, 0.0),
        frame(0.0, 4.0, 0.0),
    ]
}

#[test]
fn a_position_solve_reaches_a_reachable_target() {
    let nodes = straight_chain();
    let request = IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target: frame(2.0, 2.5, 0.0),
        kind: IkKind::Position,
        pole: None,
        weight: 1.0,
    };
    let solution = solve_ik(&request);
    assert!(
        solution.error <= IK_TOLERANCE,
        "expected convergence within {IK_TOLERANCE}, got {}",
        solution.error
    );
    assert!(solution.iterations >= 1 && solution.iterations <= rbx_physics::IK_MAX_ITERATIONS);
    let tip = solution.nodes[2].position();
    assert_vec_near(tip, vec3(2.0, 2.5, 0.0), 2.0 * IK_TOLERANCE);
    // The chain root rotates in place; its pivot is the fixed base of the
    // chain, which is what keeps the segment lengths.
    assert_eq!(solution.nodes[0].position(), nodes[0].position());
    // Rotating sub-chains about their origins preserves every segment length.
    assert_near(
        (solution.nodes[1].position() - solution.nodes[0].position()).magnitude(),
        2.0,
        1e-4,
    );
    assert_near(
        (solution.nodes[2].position() - solution.nodes[1].position()).magnitude(),
        2.0,
        1e-4,
    );
}

#[test]
fn a_reachable_solve_is_repeatable() {
    let nodes = straight_chain();
    let request = IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target: frame(-1.0, 3.0, 1.0),
        kind: IkKind::Position,
        pole: Some(vec3(0.0, 0.0, -5.0)),
        weight: 1.0,
    };
    let first = solve_ik(&request);
    let second = solve_ik(&request);
    assert_eq!(first, second);
}

#[test]
fn an_unreachable_target_reports_the_remaining_error() {
    let nodes = straight_chain();
    let request = IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target: frame(0.0, 100.0, 0.0),
        kind: IkKind::Position,
        pole: None,
        weight: 1.0,
    };
    let solution = solve_ik(&request);
    assert!(
        solution.error > 90.0,
        "the 4-stud chain cannot reach 100 studs, got error {}",
        solution.error
    );
    assert!(
        solution
            .nodes
            .iter()
            .all(|node| node.position().y.is_finite())
    );
    // The chain extends along the target direction as far as it can.
    assert_vec_near(solution.nodes[2].position(), vec3(0.0, 4.0, 0.0), 1e-3);
}

#[test]
fn weight_zero_returns_the_input_pose() {
    let nodes = straight_chain();
    let request = IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target: frame(2.0, 2.5, 0.0),
        kind: IkKind::Position,
        pole: None,
        weight: 0.0,
    };
    let solution = solve_ik(&request);
    assert_eq!(solution.nodes, nodes);
}

#[test]
fn weight_blends_between_the_input_and_solved_poses() {
    let nodes = vec![
        frame(0.0, 0.0, 0.0),
        frame(1.0, 1.0, 0.0),
        frame(2.0, 2.0, 0.0),
    ];
    let target = frame(2.0, 0.0, 0.0);
    let full = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::Position,
        pole: None,
        weight: 1.0,
    });
    let half = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::Position,
        pole: None,
        weight: 0.5,
    });
    assert!(full.error < 1e-2);
    for (index, node) in half.nodes.iter().enumerate() {
        let blended = nodes[index].lerp(full.nodes[index], 0.5);
        assert_vec_near(node.position(), blended.position(), 1e-4);
    }
    assert!(half.error > full.error, "half weight is less converged");
}

#[test]
fn the_pole_chooses_the_bend_side() {
    let nodes = vec![
        frame(0.0, 0.0, 0.0),
        frame(1.0, 1.0, 0.0),
        frame(2.0, 2.0, 0.0),
    ];
    let target = frame(2.0, 0.0, 0.0);
    let toward_negative_y = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::Position,
        pole: Some(vec3(1.0, -10.0, 0.0)),
        weight: 1.0,
    });
    let toward_positive_y = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::Position,
        pole: Some(vec3(1.0, 10.0, 0.0)),
        weight: 1.0,
    });
    assert!(
        toward_negative_y.nodes[1].position().y < -0.1,
        "the elbow bends toward -Y, got {:?}",
        toward_negative_y.nodes[1].position()
    );
    assert!(
        toward_positive_y.nodes[1].position().y > 0.1,
        "the elbow bends toward +Y, got {:?}",
        toward_positive_y.nodes[1].position()
    );
    // The pole rotation happens about the root-effector axis, so both poses
    // still reach the target.
    assert!(toward_negative_y.error <= IK_TOLERANCE);
    assert!(toward_positive_y.error <= IK_TOLERANCE);
}

#[test]
fn look_at_points_the_effector_look_axis_at_the_target() {
    let nodes = straight_chain();
    let target = frame(3.0, 2.0, 1.0);
    let solution = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::LookAt,
        pole: None,
        weight: 1.0,
    });
    assert!(solution.error <= IK_TOLERANCE);
    let tip = solution.nodes[2].position();
    let look = solution.nodes[2].look_vector();
    let wanted = (target.position() - tip).unit();
    assert!(
        look.dot(wanted) > 0.999,
        "the look axis should point at the target, got {look:?} against {wanted:?}"
    );
}

#[test]
fn a_transform_solve_matches_the_target_orientation() {
    let nodes = straight_chain();
    let target =
        CFrame::from_position(vec3(2.0, 2.5, 0.0)) * CFrame::from_axis_angle(Vector3::Z_AXIS, 0.7);
    let solution = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::Transform,
        pole: None,
        weight: 1.0,
    });
    assert_vec_near(
        solution.nodes[2].position(),
        target.position(),
        2.0 * IK_TOLERANCE,
    );
    let right = solution.nodes[2].right_vector();
    let wanted = target.right_vector();
    assert!(right.dot(wanted) > 0.9999, "orientation follows the target");
}

#[test]
fn a_rotation_only_solve_keeps_the_effector_in_place() {
    let nodes = straight_chain();
    let target = CFrame::from_position(vec3(10.0, 10.0, 10.0))
        * CFrame::from_axis_angle(Vector3::Y_AXIS, 1.2);
    let solution = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target,
        kind: IkKind::Rotation,
        pole: None,
        weight: 1.0,
    });
    assert_vec_near(solution.nodes[2].position(), vec3(0.0, 4.0, 0.0), 1e-6);
    let right = solution.nodes[2].right_vector();
    assert!(right.dot(target.right_vector()) > 0.9999);
}

#[test]
fn an_empty_chain_is_a_no_op() {
    let nodes: Vec<CFrame> = Vec::new();
    let solution = solve_ik(&IkRequest {
        nodes: &nodes,
        effector: CFrame::IDENTITY,
        target: CFrame::IDENTITY,
        kind: IkKind::Transform,
        pole: None,
        weight: 1.0,
    });
    assert!(solution.nodes.is_empty());
    assert_eq!(solution.error, 0.0);
}
