//! Client-side application of `0x85` and the no-echo upload path.
//!
//! A remote assembly's CFrame and velocities are written into a replica
//! [`rbx_dom::Dom`] with load-mode writes, which bypass the script-facing
//! access tags but still emit ordinary change signals. The applied frame is
//! remembered so [`PhysicsReplica::encode_upload`] can tell an authoritative
//! remote transform from a local simulation result.
//!
//! Without that memory a client would write the replicated CFrame into its
//! tree, read it back as a local change and upload it again. For a character
//! that round trip looks like a teleport: the server would relay the same
//! transform with a new timestamp and the local predictor would snap. The
//! upload path therefore emits a body only when its current values differ
//! from the last remotely applied values.

use std::collections::HashMap;

use rbx_dom::{Dom, Instance};
use rbx_variant::{EnumValue, Ref, Variant};

use rbx_math::{CFrame, Vector3};

use crate::roblox::messages::Referent;
use crate::roblox::visual::referent_to_ref;

use super::PhysicsError;
use super::packet::{ClientBody, HumanoidState, PhysicsFrame, PhysicsPacket, ServerBody};

/// The last motion applied to one replica.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppliedMotion {
    /// The transform.
    pub cframe: CFrame,
    /// Linear velocity.
    pub linear_velocity: Vector3,
    /// Angular velocity.
    pub angular_velocity: Vector3,
    /// The sender's humanoid state at that sample.
    pub humanoid_state: HumanoidState,
}

/// One body the apply pass wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedBody {
    /// The wire identity.
    pub referent: Referent,
    /// The local replica.
    pub reference: Ref,
    /// The applied motion.
    pub frame: PhysicsFrame,
    /// The humanoid state carried by the root entry.
    pub humanoid_state: HumanoidState,
    /// Whether this body is a child assembly rather than the root.
    pub child: bool,
}

/// The result of applying one server packet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhysicsApplyReport {
    /// Bodies whose replica existed and was written.
    pub applied: Vec<AppliedBody>,
    /// Bodies with no bound replica.
    pub skipped: Vec<Referent>,
    /// Humanoids whose `NetworkHumanoidState` was written.
    pub humanoids: Vec<(Ref, HumanoidState)>,
}

/// A client replica's physics state and referent bindings.
#[derive(Debug, Clone, Default)]
pub struct PhysicsReplica {
    local_peer: u32,
    bindings: HashMap<Referent, Ref>,
    applied: HashMap<Ref, AppliedMotion>,
}

impl PhysicsReplica {
    /// A replica that maps server referents by instance id.
    pub fn new(local_peer: u32) -> Self {
        Self {
            local_peer,
            bindings: HashMap::new(),
            applied: HashMap::new(),
        }
    }

    /// Binds a wire referent to a replica the tree allocated locally.
    pub fn bind(&mut self, referent: Referent, reference: Ref) {
        self.bindings.insert(referent, reference);
    }

    /// Resolves a wire referent to a replica reference.
    pub fn resolve(&self, referent: Referent) -> Option<Ref> {
        self.bindings
            .get(&referent)
            .copied()
            .or_else(|| referent_to_ref(referent, self.local_peer))
    }

    /// The last remotely applied motion for `reference`.
    pub fn last_remote(&self, reference: Ref) -> Option<&AppliedMotion> {
        self.applied.get(&reference)
    }

    /// Applies a server-to-client packet.
    ///
    /// The write is wrapped in [`Dom::without_event_observer`] so a host that
    /// mirrors tree changes as local actions does not mistake an
    /// authoritative transform for a script write. The drain queue still
    /// records the change, as the DOM contract requires.
    ///
    /// # Errors
    ///
    /// Returns [`PhysicsError::InvalidField`] for a client-direction packet
    /// and [`PhysicsError::Dom`] when the replica refuses a property write.
    pub fn apply(
        &mut self,
        dom: &Dom,
        packet: &PhysicsPacket,
    ) -> Result<PhysicsApplyReport, PhysicsError> {
        let PhysicsPacket::Server(bodies) = packet else {
            return Err(PhysicsError::InvalidField(
                "a client replica applies server physics packets only",
            ));
        };
        let mut report = PhysicsApplyReport::default();
        for body in bodies {
            self.apply_server_body(dom, body, &mut report)?;
        }
        Ok(report)
    }

    /// Encodes the local upload for the assemblies this client owns.
    ///
    /// Only a body whose current transform or velocities differ from the last
    /// remote value is included. Applying a packet and immediately calling
    /// this method therefore produces `Ok(None)`, not an echo. The baseline
    /// is advanced to the uploaded value, so one local move produces one
    /// upload.
    ///
    /// # Errors
    ///
    /// Returns a typed error when a replica property has an unexpected type
    /// or the encoded packet exceeds the body limits.
    pub fn encode_upload(
        &mut self,
        dom: &Dom,
        owned: &[Referent],
        limits: &super::PhysicsLimits,
    ) -> Result<Option<PhysicsPacket>, PhysicsError> {
        let mut bodies = Vec::new();
        for referent in owned {
            let Some(reference) = self.resolve(*referent) else {
                continue;
            };
            let Some(instance) = dom.instance(reference) else {
                continue;
            };
            let frame = read_frame(&instance)?;
            let humanoid_state = read_humanoid_state(&instance);
            if let Some(previous) = self.applied.get(&reference)
                && previous.cframe == frame.cframe
                && previous.linear_velocity == frame.linear_velocity
                && previous.angular_velocity == frame.angular_velocity
                && previous.humanoid_state == humanoid_state
            {
                continue;
            }
            self.applied.insert(
                reference,
                AppliedMotion {
                    cframe: frame.cframe,
                    linear_velocity: frame.linear_velocity,
                    angular_velocity: frame.angular_velocity,
                    humanoid_state,
                },
            );
            bodies.push(ClientBody {
                referent: *referent,
                humanoid_state,
                motors: Vec::new(),
                frame,
                unknown_flags: 0,
            });
        }
        if bodies.is_empty() {
            return Ok(None);
        }
        let packet = PhysicsPacket::Client(bodies);
        // Validate the caps now rather than at the first send.
        packet.encode_body(limits)?;
        Ok(Some(packet))
    }

    fn apply_server_body(
        &mut self,
        dom: &Dom,
        body: &ServerBody,
        report: &mut PhysicsApplyReport,
    ) -> Result<(), PhysicsError> {
        let Some(reference) = self.resolve(body.referent) else {
            report.skipped.push(body.referent);
            return Ok(());
        };
        let Some(instance) = dom.instance(reference) else {
            report.skipped.push(body.referent);
            return Ok(());
        };
        // A server that does not interpolate sends `historyCount = 0`. The
        // motion is absent but the humanoid state and child bodies are still
        // authoritative, so they are applied.
        if let Some(frame) = body.latest() {
            write_frame(dom, &instance, &frame)?;
            self.applied.insert(
                reference,
                AppliedMotion {
                    cframe: frame.cframe,
                    linear_velocity: frame.linear_velocity,
                    angular_velocity: frame.angular_velocity,
                    humanoid_state: body.humanoid_state,
                },
            );
            report.applied.push(AppliedBody {
                referent: body.referent,
                reference,
                frame,
                humanoid_state: body.humanoid_state,
                child: false,
            });
        }
        let humanoid = find_humanoid(&instance);
        if let Some(humanoid) = &humanoid {
            write_humanoid_state(humanoid, body.humanoid_state)?;
            report
                .humanoids
                .push((humanoid.referent(), body.humanoid_state));
        }
        for child in &body.children {
            let Some(child_reference) = self.resolve(child.referent) else {
                report.skipped.push(child.referent);
                continue;
            };
            let Some(child_instance) = dom.instance(child_reference) else {
                report.skipped.push(child.referent);
                continue;
            };
            write_frame(dom, &child_instance, &child.frame)?;
            self.applied.insert(
                child_reference,
                AppliedMotion {
                    cframe: child.frame.cframe,
                    linear_velocity: child.frame.linear_velocity,
                    angular_velocity: child.frame.angular_velocity,
                    humanoid_state: body.humanoid_state,
                },
            );
            report.applied.push(AppliedBody {
                referent: child.referent,
                reference: child_reference,
                frame: child.frame,
                humanoid_state: body.humanoid_state,
                child: true,
            });
        }
        Ok(())
    }
}

fn write_frame(dom: &Dom, instance: &Instance, frame: &PhysicsFrame) -> Result<(), PhysicsError> {
    dom.without_event_observer(|| {
        instance.load_property("CFrame", Variant::CFrame(frame.cframe))?;
        instance.load_property(
            "AssemblyLinearVelocity",
            Variant::Vector3(frame.linear_velocity),
        )?;
        instance.load_property(
            "AssemblyAngularVelocity",
            Variant::Vector3(frame.angular_velocity),
        )?;
        Ok::<(), rbx_dom::DomError>(())
    })?;
    Ok(())
}

fn read_frame(instance: &Instance) -> Result<PhysicsFrame, PhysicsError> {
    let cframe = match instance.get_property_for_load("CFrame") {
        Some(Variant::CFrame(value)) => value,
        Some(_) => return Err(PhysicsError::InvalidField("CFrame property type")),
        None => CFrame::IDENTITY,
    };
    let linear_velocity = match instance.get_property_for_load("AssemblyLinearVelocity") {
        Some(Variant::Vector3(value)) => value,
        Some(_) => return Err(PhysicsError::InvalidField("linear velocity property type")),
        None => Vector3::ZERO,
    };
    let angular_velocity = match instance.get_property_for_load("AssemblyAngularVelocity") {
        Some(Variant::Vector3(value)) => value,
        Some(_) => return Err(PhysicsError::InvalidField("angular velocity property type")),
        None => Vector3::ZERO,
    };
    Ok(PhysicsFrame::new(cframe, linear_velocity, angular_velocity))
}

fn read_humanoid_state(instance: &Instance) -> HumanoidState {
    let Some(humanoid) = find_humanoid(instance) else {
        return HumanoidState::None;
    };
    match humanoid.get_property_for_load("NetworkHumanoidState") {
        Some(Variant::Enum(value)) => HumanoidState::from_ordinal(value.0 as u8),
        _ => HumanoidState::None,
    }
}

fn write_humanoid_state(humanoid: &Instance, state: HumanoidState) -> Result<(), PhysicsError> {
    let value = Variant::Enum(EnumValue(u32::from(state.ordinal())));
    humanoid.load_property("NetworkHumanoidState", value)?;
    Ok(())
}

/// Finds the Humanoid that owns `instance`.
///
/// A character is a `Model` with a `Humanoid` child and several part
/// children. The search starts at the part, then checks each ancestor's
/// direct children, so a sibling Humanoid is found without a breadth-first
/// walk of the whole tree. A Humanoid nested under a part is not considered.
fn find_humanoid(instance: &Instance) -> Option<Instance> {
    let mut current = Some(instance.clone());
    while let Some(node) = current {
        if node.is_a("Humanoid") {
            return Some(node);
        }
        let parent = node.parent()?;
        for child in parent.children() {
            if child.is_a("Humanoid") {
                return Some(child);
            }
        }
        current = Some(parent);
    }
    None
}
