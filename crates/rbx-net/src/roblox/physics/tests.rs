//! Unit tests for the `0x85` body and its timestamp wrapper.

use rbx_math::{CFrame, Vector3};

use super::packet::{
    ClientBody, HistoryFrame, HumanoidState, PhysicsDirection, PhysicsMessage, PhysicsPacket,
    PhysicsSnapshot, PhysicsTimestamp, ServerBody,
};
use super::quant::Motor;
use super::{PhysicsError, PhysicsFrame, PhysicsLimits};

const T12: [u8; 22] = [
    0x01, 0x2A, 0x00, 0x00, 0x00, // body referent
    0x00, // flags: FallingDown, child bit clear
    0x00, // motor count
    0x00, 0x00, 0x00, 0x00, 0x00, // cframe flags + packed position
    0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, // mode 3, three zero components
    0x00, // linear velocity
    0x00, // angular velocity
    0x00, // no platform child
    0x00, // null referent terminates the entry list
];

#[test]
fn t12_client_body_decodes() {
    let packet = PhysicsPacket::decode_body(
        &T12,
        PhysicsDirection::ClientToServer,
        &PhysicsLimits::DEFAULT,
    )
    .expect("T12");
    let PhysicsPacket::Client(bodies) = packet else {
        panic!("T12 is a client-to-server body");
    };
    assert_eq!(bodies.len(), 1);
    let body = &bodies[0];
    assert_eq!(body.referent.peer, 1);
    assert_eq!(body.referent.instance, 42);
    assert_eq!(body.humanoid_state, HumanoidState::FallingDown);
    assert!(body.motors.is_empty());
    assert_eq!(body.frame.cframe, CFrame::IDENTITY);
    assert_eq!(body.frame.linear_velocity, Vector3::ZERO);
    assert_eq!(body.frame.angular_velocity, Vector3::ZERO);
    assert_eq!(body.frame.platform_child, None);
}

#[test]
fn server_history_and_children_round_trip() {
    let root = crate::roblox::messages::Referent {
        peer: 1,
        instance: 7,
    };
    let child = crate::roblox::messages::Referent {
        peer: 1,
        instance: 8,
    };
    let frame = PhysicsFrame {
        cframe: CFrame::from_components(
            12.5, -3.25, 400.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0,
        ),
        linear_velocity: Vector3::new(2.5, -1.0, 0.25),
        angular_velocity: Vector3::new(0.0, 1.5, -0.5),
        platform_child: Some(crate::roblox::messages::Referent {
            peer: 1,
            instance: 9,
        }),
    };
    let mut body = ServerBody::new(root, HumanoidState::Jumping);
    body.history.push(HistoryFrame::new(0.05, frame));
    body.history.push(HistoryFrame::new(0.05, frame));
    body.motors.push(Motor {
        position: Some(Vector3::new(1.0, 2.0, 3.0)),
        rotation: Some(CFrame::from_axis_angle(Vector3::new(0.0, 1.0, 0.0), 0.75)),
    });
    body.children.push(super::packet::ChildBody::new(
        child,
        PhysicsFrame::at(CFrame::new(1.0, 2.0, 3.0)),
    ));
    let packet = PhysicsPacket::Server(vec![body]);
    let bytes = packet
        .encode_body(&PhysicsLimits::DEFAULT)
        .expect("encode body");
    let decoded = PhysicsPacket::decode_body(
        &bytes,
        PhysicsDirection::ServerToClient,
        &PhysicsLimits::DEFAULT,
    )
    .expect("decode body");
    let PhysicsPacket::Server(bodies) = decoded else {
        panic!("server packet");
    };
    assert_eq!(bodies.len(), 1);
    let body = &bodies[0];
    assert_eq!(body.humanoid_state, HumanoidState::Jumping);
    assert_eq!(body.history.len(), 2);
    assert_eq!(
        body.history[0].frame.platform_child,
        Some(crate::roblox::messages::Referent {
            peer: 1,
            instance: 9,
        })
    );
    assert_eq!(body.children.len(), 1);
    assert_eq!(body.children[0].referent, child);
    assert!(
        body.children[0]
            .frame
            .cframe
            .fuzzy_eq_with(CFrame::new(1.0, 2.0, 3.0), 0.01)
    );
    assert_eq!(body.motors.len(), 1);
}

#[test]
fn empty_packets_round_trip() {
    for direction in [
        PhysicsDirection::ClientToServer,
        PhysicsDirection::ServerToClient,
    ] {
        let packet = match direction {
            PhysicsDirection::ClientToServer => PhysicsPacket::Client(Vec::new()),
            PhysicsDirection::ServerToClient => PhysicsPacket::Server(Vec::new()),
        };
        let bytes = packet.encode_body(&PhysicsLimits::DEFAULT).expect("encode");
        assert_eq!(bytes, vec![0x00]);
        let decoded =
            PhysicsPacket::decode_body(&bytes, direction, &PhysicsLimits::DEFAULT).expect("decode");
        assert_eq!(decoded, packet);
    }
}

#[test]
fn timestamp_wrapper_forms_round_trip() {
    let packet = PhysicsPacket::Client(vec![ClientBody {
        referent: crate::roblox::messages::Referent {
            peer: 1,
            instance: 1,
        },
        humanoid_state: HumanoidState::Running,
        motors: Vec::new(),
        frame: PhysicsFrame::at(CFrame::new(1.0, 2.0, 3.0)),
        unknown_flags: 0x80,
    }]);
    for timestamp in [
        None,
        Some(PhysicsTimestamp {
            first: 7,
            second: None,
        }),
        Some(PhysicsTimestamp {
            first: 7,
            second: Some(9),
        }),
    ] {
        let message = PhysicsMessage {
            timestamp,
            packet: packet.clone(),
        };
        let bytes = message.encode(&PhysicsLimits::DEFAULT).expect("encode");
        let decoded = PhysicsMessage::decode(
            &bytes,
            PhysicsDirection::ClientToServer,
            &PhysicsLimits::DEFAULT,
        )
        .expect("decode");
        assert_eq!(decoded, message);
    }
}

#[test]
fn snapshot_splits_at_body_boundaries() {
    let mut snapshot = PhysicsSnapshot::new();
    for instance in 0..3u32 {
        let mut body = ServerBody::new(
            crate::roblox::messages::Referent {
                peer: 1,
                instance: instance + 1,
            },
            HumanoidState::Running,
        );
        body.history.push(HistoryFrame::new(
            0.05,
            PhysicsFrame::at(CFrame::new(0.0, 0.0, 0.0)),
        ));
        snapshot.push(body);
    }
    let limits = PhysicsLimits {
        max_message_bytes: 48,
        ..PhysicsLimits::DEFAULT
    };
    let packets = snapshot.encode_packets(&limits).expect("packets");
    assert!(packets.len() >= 2, "snapshot should split");
    let mut bodies = 0;
    for packet in packets {
        let decoded = PhysicsMessage::decode(&packet, PhysicsDirection::ServerToClient, &limits)
            .expect("decode");
        let PhysicsPacket::Server(entries) = decoded.packet else {
            panic!("server packet");
        };
        bodies += entries.len();
    }
    assert_eq!(bodies, 3);
}

#[test]
fn malformed_sweeps_are_typed() {
    let limits = PhysicsLimits::DEFAULT;
    for length in 0..T12.len() {
        let result =
            PhysicsPacket::decode_body(&T12[..length], PhysicsDirection::ClientToServer, &limits);
        assert!(result.is_err(), "truncation at {length} was accepted");
    }
    let mut state = 0x9E37_79B9u32;
    for _ in 0..2_000 {
        let mut bytes = T12;
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let index = (state as usize) % bytes.len();
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        bytes[index] ^= (state >> 24) as u8;
        let _ = PhysicsPacket::decode_body(&bytes, PhysicsDirection::ClientToServer, &limits);
        let _ = PhysicsPacket::decode_body(&bytes, PhysicsDirection::ServerToClient, &limits);
    }
}

#[test]
fn over_limit_counts_are_rejected() {
    let limits = PhysicsLimits {
        max_motors: 1,
        ..PhysicsLimits::DEFAULT
    };
    let packet = PhysicsPacket::Client(vec![ClientBody {
        referent: crate::roblox::messages::Referent {
            peer: 1,
            instance: 1,
        },
        humanoid_state: HumanoidState::Running,
        motors: vec![Motor::EMPTY, Motor::EMPTY],
        frame: PhysicsFrame::at(CFrame::IDENTITY),
        unknown_flags: 0,
    }]);
    let error = packet.encode_body(&limits).expect_err("over limit");
    assert!(matches!(error, PhysicsError::LimitExceeded { .. }));
}
