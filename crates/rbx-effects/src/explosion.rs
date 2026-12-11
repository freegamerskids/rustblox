//! `Explosion` detonation, `Hit` ordering, impulses, joint breaks, crater
//! requests and the cleanup timer.
//!
//! The blast phase is row 5 work. It produces records that a host applies to
//! physics and terrain; this crate never mutates assemblies or voxels itself.

use rbx_math::{CFrame, Vector3};

use crate::enums::ExplosionType;
use crate::id::EffectId;

/// A base-part identity in the host's world.
pub type PartId = u64;
/// A joint or weld identity in the host's world.
pub type JointId = u64;
/// An assembly identity in the host's physics world.
pub type AssemblyId = u64;

/// The divisor that turns blast pressure into impulse magnitude.
pub const BLAST_IMPULSE_DIVISOR: f32 = 6080.0;

/// A base part as the blast query sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartSnapshot {
    /// The part's instance id.
    pub id: PartId,
    /// Its world CFrame.
    pub cframe: CFrame,
    /// Its size in studs.
    pub size: Vector3,
    /// The assembly mass in RMU.
    pub mass: f32,
    /// Whether the part is anchored.
    pub anchored: bool,
    /// The assembly the part belongs to, when the host tracks one.
    pub assembly: Option<AssemblyId>,
}

impl PartSnapshot {
    /// Builds an unanchored part in its own assembly with mass 1.
    pub const fn new(id: PartId, cframe: CFrame, size: Vector3) -> Self {
        Self {
            id,
            cframe,
            size,
            mass: 1.0,
            anchored: false,
            assembly: None,
        }
    }
}

/// The joint kinds an explosion can break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointKind {
    /// A `JointInstance`; its world point is `Part0.CFrame * C0`.
    JointInstance,
    /// A `WeldConstraint`; its world point is the midpoint of the parts.
    WeldConstraint,
}

/// A joint as the blast query sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointSnapshot {
    /// The joint's instance id.
    pub id: JointId,
    /// The kind of joint.
    pub kind: JointKind,
    /// The world point the spec uses for the break test.
    pub point: Vector3,
}

impl JointSnapshot {
    /// Builds a joint at a world point.
    pub const fn new(id: JointId, kind: JointKind, point: Vector3) -> Self {
        Self { id, kind, point }
    }
}

/// The Workspace snapshot the blast phase queries.
#[derive(Debug, Clone, Copy)]
pub struct BlastWorld<'a> {
    /// Every `BasePart` in `Workspace`, in depth-first child order.
    pub parts: &'a [PartSnapshot],
    /// Every `JointInstance` and `WeldConstraint` in `Workspace`.
    pub joints: &'a [JointSnapshot],
}

impl<'a> BlastWorld<'a> {
    /// Builds a world snapshot from borrowed lists.
    pub const fn new(parts: &'a [PartSnapshot], joints: &'a [JointSnapshot]) -> Self {
        Self { parts, joints }
    }

    /// An empty world.
    pub const fn empty() -> Self {
        Self {
            parts: &[],
            joints: &[],
        }
    }
}

impl Default for BlastWorld<'_> {
    fn default() -> Self {
        Self::empty()
    }
}

/// The public properties of an `Explosion`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExplosionProperties {
    /// Blast pressure in RMU; clamped below at zero.
    pub blast_pressure: f32,
    /// Blast radius in studs; clamped to `0..=100`.
    pub blast_radius: f32,
    /// Fraction of the radius used for joint breaking.
    pub destroy_joint_radius_percent: f32,
    /// Crater behaviour.
    pub explosion_type: ExplosionType,
    /// Hidden visual-only local transparency modifier.
    pub local_transparency_modifier: f32,
    /// World-space blast centre.
    pub position: Vector3,
    /// Visual and cleanup time scale, clamped `0..=1`.
    pub time_scale: f32,
    /// Hides the visual only.
    pub visible: bool,
}

impl Default for ExplosionProperties {
    fn default() -> Self {
        Self {
            blast_pressure: 500_000.0,
            blast_radius: 4.0,
            destroy_joint_radius_percent: 1.0,
            explosion_type: ExplosionType::Craters,
            local_transparency_modifier: 0.0,
            position: Vector3::new(0.0, 0.0, 0.0),
            time_scale: 1.0,
            visible: true,
        }
    }
}

/// One ordered output record of the blast phase.
#[derive(Debug, Clone, PartialEq)]
pub enum BlastEvent {
    /// An explosion became armed and detonated.
    Detonated {
        /// The explosion instance.
        explosion: EffectId,
        /// The blast centre read at detonation.
        position: Vector3,
        /// The clamped radius.
        radius: f32,
        /// Whether the blast query ran.
        in_workspace: bool,
    },
    /// An impulse to add to an assembly at its centre of mass.
    Impulse {
        /// The explosion instance.
        explosion: EffectId,
        /// The part that contributed.
        part: PartId,
        /// The assembly, when the host tracks one.
        assembly: Option<AssemblyId>,
        /// The instantaneous velocity change.
        delta_velocity: Vector3,
    },
    /// One `Hit` dispatch.
    Hit {
        /// The explosion instance.
        explosion: EffectId,
        /// The part that was hit.
        part: PartId,
        /// Closest-point distance in studs.
        distance: f32,
    },
    /// A joint to remove.
    JointBroken {
        /// The explosion instance.
        explosion: EffectId,
        /// The joint to remove.
        joint: JointId,
    },
    /// A terrain crater request.
    Crater {
        /// The explosion instance.
        explosion: EffectId,
        /// Sphere centre.
        center: Vector3,
        /// Sphere radius in studs.
        radius: f32,
    },
    /// The client queued the visual burst.
    BurstQueued {
        /// The explosion instance.
        explosion: EffectId,
    },
    /// The cleanup timer expired; the host must set `Parent = nil`.
    Unparent {
        /// The explosion instance.
        explosion: EffectId,
    },
}

/// The ordered records produced by one blast phase.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlastFrame {
    /// Records in engine order.
    pub events: Vec<BlastEvent>,
}

/// A queued visual burst.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BurstSpawn {
    pub position: Vector3,
    pub local_transparency_modifier: f32,
    pub time_scale: f32,
}

#[derive(Debug, Clone, Copy)]
struct Detonation {
    radius: f32,
    pressure: f32,
    joint_fraction: f32,
    explosion_type: ExplosionType,
    position: Vector3,
    visible: bool,
}

/// An `Explosion`'s arming flag, detonation snapshot and cleanup timer.
#[derive(Debug, Clone)]
pub struct Explosion {
    properties: ExplosionProperties,
    in_data_model: bool,
    in_workspace: bool,
    detonated: bool,
    detonation: Option<Detonation>,
    cleanup_elapsed: f64,
    cleanup_base: f64,
    unparented: bool,
}

impl Explosion {
    /// Builds an explosion that is already a Workspace descendant.
    pub fn new(properties: ExplosionProperties) -> Self {
        Self {
            properties,
            in_data_model: true,
            in_workspace: true,
            detonated: false,
            detonation: None,
            cleanup_elapsed: 0.0,
            cleanup_base: 0.0,
            unparented: false,
        }
    }

    /// The explosion's properties.
    pub fn properties(&self) -> &ExplosionProperties {
        &self.properties
    }

    /// Mutable properties.
    pub fn properties_mut(&mut self) -> &mut ExplosionProperties {
        &mut self.properties
    }

    /// Whether the explosion has detonated.
    pub const fn detonated(&self) -> bool {
        self.detonated
    }

    /// Whether the cleanup timer has asked the host to unparent it.
    pub const fn unparented(&self) -> bool {
        self.unparented
    }

    /// The cleanup delay in effect seconds.
    ///
    /// Before detonation this is computed from the current radius; afterwards
    /// it is the value fixed at detonation.
    pub fn cleanup_delay(&self) -> f32 {
        if self.detonation.is_some() {
            self.cleanup_base as f32
        } else {
            cleanup_delay_for(clamp(self.properties.blast_radius, 0.0, 100.0))
        }
    }

    /// The accumulated cleanup effect time.
    pub const fn cleanup_elapsed(&self) -> f64 {
        self.cleanup_elapsed
    }

    /// Updates whether the instance is a DataModel/Workspace descendant.
    pub fn set_parenting(&mut self, in_data_model: bool, in_workspace: bool) {
        self.in_data_model = in_data_model;
        self.in_workspace = in_data_model && in_workspace;
    }

    /// Runs the row-5 blast phase for this explosion.
    pub(crate) fn blast_step(
        &mut self,
        id: EffectId,
        frame_delta: f64,
        world: &BlastWorld<'_>,
        client: bool,
    ) -> (Vec<BlastEvent>, Option<BurstSpawn>) {
        let mut events = Vec::new();
        let mut burst = None;
        if !self.in_data_model || self.unparented {
            return (events, burst);
        }
        if !self.detonated {
            self.detonated = true;
            let radius = clamp(self.properties.blast_radius, 0.0, 100.0);
            let pressure = clamp(self.properties.blast_pressure, 0.0, f32::MAX);
            let joint_fraction = clamp(self.properties.destroy_joint_radius_percent, 0.0, 1.0);
            let explosion_type = self.properties.explosion_type;
            let position = self.properties.position;
            let visible = self.properties.visible;
            self.cleanup_base = f64::from(cleanup_delay_for(radius));
            self.detonation = Some(Detonation {
                radius,
                pressure,
                joint_fraction,
                explosion_type,
                position,
                visible,
            });
            events.push(BlastEvent::Detonated {
                explosion: id,
                position,
                radius,
                in_workspace: self.in_workspace,
            });
            if self.in_workspace
                && let Some(detonation) = self.detonation
            {
                self.process_blast(id, detonation, world, client, &mut events, &mut burst);
            }
        }
        if self.detonation.is_some() {
            let scale = f64::from(clamp(self.properties.time_scale, 0.0, 1.0));
            let delta = if frame_delta > 0.0 { frame_delta } else { 0.0 };
            self.cleanup_elapsed += delta * scale;
            if self.cleanup_elapsed + 1e-9 >= self.cleanup_base {
                self.unparented = true;
                self.in_data_model = false;
                self.in_workspace = false;
                events.push(BlastEvent::Unparent { explosion: id });
            }
        }
        (events, burst)
    }

    fn process_blast(
        &self,
        id: EffectId,
        detonation: Detonation,
        world: &BlastWorld<'_>,
        client: bool,
        events: &mut Vec<BlastEvent>,
        burst: &mut Option<BurstSpawn>,
    ) {
        let radius = detonation.radius;
        let pressure = detonation.pressure;
        let centre = detonation.position;
        for part in world.parts {
            let distance = closest_distance(part, centre);
            if !distance.is_finite() || distance > radius {
                continue;
            }
            if pressure > 0.0 && !part.anchored && part.mass.is_finite() && part.mass > 0.0 {
                let direction =
                    normalize_or(part.cframe.position() - centre, Vector3::new(0.0, 1.0, 0.0));
                let delta_velocity = direction * (pressure / BLAST_IMPULSE_DIVISOR / part.mass);
                events.push(BlastEvent::Impulse {
                    explosion: id,
                    part: part.id,
                    assembly: part.assembly,
                    delta_velocity,
                });
            }
            events.push(BlastEvent::Hit {
                explosion: id,
                part: part.id,
                distance,
            });
        }
        let joint_radius = detonation.joint_fraction * radius;
        if pressure > 0.0 && joint_radius > 0.0 {
            for joint in world.joints {
                if (joint.point - centre).magnitude() <= joint_radius {
                    events.push(BlastEvent::JointBroken {
                        explosion: id,
                        joint: joint.id,
                    });
                }
            }
        }
        if pressure > 0.0 && detonation.explosion_type == ExplosionType::Craters {
            events.push(BlastEvent::Crater {
                explosion: id,
                center: centre,
                radius,
            });
        }
        if client && detonation.visible {
            *burst = Some(BurstSpawn {
                position: centre,
                local_transparency_modifier: self.properties.local_transparency_modifier,
                time_scale: self.properties.time_scale,
            });
            events.push(BlastEvent::BurstQueued { explosion: id });
        }
    }
}

fn cleanup_delay_for(radius: f32) -> f32 {
    if radius < 1.0 {
        3.0
    } else {
        3.0 - 1.0 / radius
    }
}

fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

fn normalize_or(vector: Vector3, fallback: Vector3) -> Vector3 {
    let magnitude = vector.magnitude();
    if magnitude > 0.0 && magnitude.is_finite() {
        vector / magnitude
    } else {
        fallback
    }
}

/// The closest point on a part's oriented box to `position`, and its distance.
///
/// This is the spec's `Hit` query; a position inside the box has distance 0.
pub fn closest_distance(part: &PartSnapshot, position: Vector3) -> f32 {
    let half = Vector3::new(
        part.size.x.max(0.001) * 0.5,
        part.size.y.max(0.001) * 0.5,
        part.size.z.max(0.001) * 0.5,
    );
    let local = part.cframe.point_to_object_space(position);
    let clamped = Vector3::new(
        local.x.clamp(-half.x, half.x),
        local.y.clamp(-half.y, half.y),
        local.z.clamp(-half.z, half.z),
    );
    let world = part.cframe.point_to_world_space(clamped);
    (position - world).magnitude()
}
