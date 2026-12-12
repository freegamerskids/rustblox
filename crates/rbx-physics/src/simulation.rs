//! The simulation half of `docs/spec/physics.md`.
//!
//! [`World`] owns the fixed-timestep schedule, gravity, the fall plane, the
//! sleep state machine, touch tracking and the constraint catalogue. The
//! numerical core lives in [`crate::solver`]; this module builds bodies from
//! the assemblies, runs the worldsteps and turns the results into the
//! observable values the script layer reads.

use std::collections::{BTreeMap, BTreeSet};

use rbx_math::{CFrame, Vector3};

use crate::assembly::Assembly;
use crate::attachment::{Attachment, AttachmentId};
use crate::constraint::{Constraint, ConstraintDesc, ConstraintId, ConstraintKind};
use crate::contact::CONTACT_TOLERANCE;
use crate::part::{Part, PartId};
use crate::solver::{
    self, BASE_TIMESTEP, ConstraintImpulse, MAX_WORLDSTEPS_PER_FRAME, PreparedConstraint,
    SleepRecord, SleepState,
};
use crate::world::World;

/// The maximum `FallenPartsDestroyHeight` magnitude, in studs.
pub const FALL_HEIGHT_LIMIT: f32 = 50_000.0;

/// The default `Workspace.Gravity`, in studs per second squared.
pub const DEFAULT_GRAVITY: f32 = 196.2;

/// The default `Workspace.AirDensity`, in RMU per stud cubed.
pub const DEFAULT_AIR_DENSITY: f32 = 0.001225;

/// The default `Workspace.FallenPartsDestroyHeight`, in studs.
pub const DEFAULT_FALLEN_PARTS_DESTROY_HEIGHT: f32 = -500.0;

/// Why a physics property write was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicsError {
    /// The value was NaN or infinite where a finite number is required.
    NonFiniteValue,
}

impl std::fmt::Display for PhysicsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PhysicsError::NonFiniteValue => formatter.write_str("the value must be finite"),
        }
    }
}

impl std::error::Error for PhysicsError {}

/// How a world schedules its solver islands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PhysicsSteppingMethod {
    /// Resolves to [`PhysicsSteppingMethod::Adaptive`].
    #[default]
    Default,
    /// Every awake island advances on every 1/240 s worldstep.
    Fixed,
    /// Each island advances at its configured [`SolverRate`].
    Adaptive,
}

/// The rate of one adaptive solver island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SolverRate {
    /// 60 Hz: one advance every four base worldsteps, with `dt = 4/240`.
    Hz60,
    /// 120 Hz: one advance every two base worldsteps, with `dt = 2/240`.
    Hz120,
    /// 240 Hz: every base worldstep.
    #[default]
    Hz240,
}

impl SolverRate {
    /// The rate in hertz.
    pub const fn hz(self) -> u32 {
        match self {
            SolverRate::Hz60 => 60,
            SolverRate::Hz120 => 120,
            SolverRate::Hz240 => 240,
        }
    }

    const fn divisor(self) -> u64 {
        match self {
            SolverRate::Hz60 => 4,
            SolverRate::Hz120 => 2,
            SolverRate::Hz240 => 1,
        }
    }
}

/// The observable kind of a touch transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchKind {
    /// The pair entered contact.
    Touched,
    /// The pair's bounds stopped overlapping.
    TouchEnded,
}

/// One `Touched` or `TouchEnded` signal invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TouchEvent {
    /// The transition.
    pub kind: TouchKind,
    /// The part whose signal fires.
    pub part: PartId,
    /// The other part, passed as the signal's argument.
    pub other: PartId,
}

/// The result of one [`World::step`] call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepReport {
    /// The number of 1/240 s worldsteps that ran.
    pub worldsteps: u32,
    /// The simulation time advanced, equal to `worldsteps / 240`.
    pub sim_delta: f32,
    /// Touch transitions collected during the frame, in dispatch order.
    pub touch_events: Vec<TouchEvent>,
    /// Parts removed by the fall plane, in ascending id order.
    pub fell: Vec<PartId>,
}

impl StepReport {
    /// The touch events of a kind, in dispatch order.
    pub fn events_of(&self, kind: TouchKind) -> impl Iterator<Item = TouchEvent> + '_ {
        self.touch_events
            .iter()
            .copied()
            .filter(move |event| event.kind == kind)
    }
}

/// The cached contact state of one unordered part pair.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TouchPair {
    pub touching: bool,
    pub outstanding: bool,
}

/// The simulation-wide mutable state that is not part of the part records.
#[derive(Debug)]
pub(crate) struct Simulation {
    pub gravity: f32,
    pub air_density: f32,
    pub global_wind: Vector3,
    pub fallen_parts_destroy_height: f32,
    pub fall_height_enabled: bool,
    pub touches_use_collision_groups: bool,
    pub stepping_method: PhysicsSteppingMethod,
    pub accumulator: f32,
    pub sim_time: f32,
    pub worldstep: u64,
    pub sleep: BTreeMap<Box<[PartId]>, SleepRecord>,
    pub touch: BTreeMap<(PartId, PartId), TouchPair>,
    /// Whether each part touched terrain on the previous worldstep.
    pub terrain_touch: BTreeMap<PartId, bool>,
    pub woken: BTreeSet<PartId>,
    pub silent: BTreeSet<PartId>,
    pub island_rates: BTreeMap<PartId, SolverRate>,
    /// The impulse each active constraint applied during the latest
    /// worldstep, keyed by constraint id.
    pub constraint_impulses: BTreeMap<ConstraintId, ConstraintImpulse>,
}

impl Default for Simulation {
    fn default() -> Self {
        Self {
            gravity: DEFAULT_GRAVITY,
            air_density: DEFAULT_AIR_DENSITY,
            global_wind: Vector3::ZERO,
            fallen_parts_destroy_height: DEFAULT_FALLEN_PARTS_DESTROY_HEIGHT,
            fall_height_enabled: true,
            touches_use_collision_groups: false,
            stepping_method: PhysicsSteppingMethod::Default,
            accumulator: 0.0,
            sim_time: 0.0,
            worldstep: 0,
            sleep: BTreeMap::new(),
            touch: BTreeMap::new(),
            terrain_touch: BTreeMap::new(),
            woken: BTreeSet::new(),
            silent: BTreeSet::new(),
            island_rates: BTreeMap::new(),
            constraint_impulses: BTreeMap::new(),
        }
    }
}

impl Simulation {
    fn resolved_stepping_method(&self) -> PhysicsSteppingMethod {
        match self.stepping_method {
            PhysicsSteppingMethod::Default => PhysicsSteppingMethod::Adaptive,
            method => method,
        }
    }
}

impl World {
    /// The gravity acceleration magnitude, in studs per second squared.
    pub fn gravity(&self) -> f32 {
        self.simulation.gravity
    }

    /// Sets `Workspace.Gravity`. Non-finite values are rejected; a negative
    /// value accelerates toward `+Y`.
    pub fn set_gravity(&mut self, gravity: f32) -> Result<(), PhysicsError> {
        if !gravity.is_finite() {
            return Err(PhysicsError::NonFiniteValue);
        }
        self.simulation.gravity = gravity;
        self.wake_all();
        Ok(())
    }

    /// `Workspace.AirDensity`, in RMU per stud cubed.
    pub fn air_density(&self) -> f32 {
        self.simulation.air_density
    }

    /// Sets `Workspace.AirDensity`. Non-finite values are rejected and
    /// negative values clamp to zero.
    pub fn set_air_density(&mut self, density: f32) -> Result<(), PhysicsError> {
        if !density.is_finite() {
            return Err(PhysicsError::NonFiniteValue);
        }
        self.simulation.air_density = density.max(0.0);
        self.wake_all();
        Ok(())
    }

    /// `Workspace.GlobalWind`.
    pub fn global_wind(&self) -> Vector3 {
        self.simulation.global_wind
    }

    /// Sets `Workspace.GlobalWind`. Non-finite vectors are rejected.
    pub fn set_global_wind(&mut self, wind: Vector3) -> Result<(), PhysicsError> {
        if !(wind.x.is_finite() && wind.y.is_finite() && wind.z.is_finite()) {
            return Err(PhysicsError::NonFiniteValue);
        }
        self.simulation.global_wind = wind;
        self.wake_all();
        Ok(())
    }

    /// `Workspace.FallenPartsDestroyHeight`.
    pub fn fallen_parts_destroy_height(&self) -> f32 {
        self.simulation.fallen_parts_destroy_height
    }

    /// Sets `Workspace.FallenPartsDestroyHeight`, clamped to
    /// `[-50000, 50000]`. Non-finite values are rejected.
    pub fn set_fallen_parts_destroy_height(&mut self, height: f32) -> Result<(), PhysicsError> {
        if !height.is_finite() {
            return Err(PhysicsError::NonFiniteValue);
        }
        self.simulation.fallen_parts_destroy_height =
            height.clamp(-FALL_HEIGHT_LIMIT, FALL_HEIGHT_LIMIT);
        Ok(())
    }

    /// `Workspace.FallHeightEnabled`.
    pub fn fall_height_enabled(&self) -> bool {
        self.simulation.fall_height_enabled
    }

    /// Enables or disables the fall plane.
    pub fn set_fall_height_enabled(&mut self, enabled: bool) {
        self.simulation.fall_height_enabled = enabled;
    }

    /// `Workspace.TouchesUseCollisionGroups`.
    pub fn touches_use_collision_groups(&self) -> bool {
        self.simulation.touches_use_collision_groups
    }

    /// Sets `Workspace.TouchesUseCollisionGroups`.
    pub fn set_touches_use_collision_groups(&mut self, enabled: bool) {
        self.simulation.touches_use_collision_groups = enabled;
        self.simulation.touch.clear();
    }

    /// The configured `Workspace.PhysicsSteppingMethod`.
    pub fn physics_stepping_method(&self) -> PhysicsSteppingMethod {
        self.simulation.stepping_method
    }

    /// Sets `Workspace.PhysicsSteppingMethod`.
    pub fn set_physics_stepping_method(&mut self, method: PhysicsSteppingMethod) {
        self.simulation.stepping_method = method;
    }

    /// The simulation time advanced so far, in seconds.
    pub fn simulation_time(&self) -> f32 {
        self.simulation.sim_time
    }

    /// The number of base worldsteps run so far.
    pub fn worldstep_count(&self) -> u64 {
        self.simulation.worldstep
    }

    /// Sets the adaptive solver rate requested for a part's island.
    ///
    /// An island uses the highest rate among its parts and the constraints and
    /// contacts that connect it to other islands, matching the frame
    /// pipeline's rule for combined mechanisms.
    pub fn set_island_rate(&mut self, part: PartId, rate: SolverRate) -> bool {
        if self.part(part).is_none() {
            return false;
        }
        self.simulation.island_rates.insert(part, rate);
        true
    }

    /// The adaptive rate requested for a part's island.
    pub fn island_rate(&self, part: PartId) -> SolverRate {
        self.simulation
            .island_rates
            .get(&part)
            .copied()
            .unwrap_or(SolverRate::Hz240)
    }

    /// Advances the world by the simulation time a scheduler frame schedules.
    ///
    /// The delta accumulates at 1/240 s resolution. A frame runs at most 16
    /// worldsteps; the remainder beyond the sixteenth is discarded, as
    /// `docs/spec/frame-pipeline.md` requires. Each worldstep uses the fixed
    /// base timestep regardless of the frame delta.
    pub fn step(&mut self, sim_delta: f32) -> StepReport {
        let delta = if sim_delta.is_finite() && sim_delta > 0.0 {
            sim_delta
        } else {
            0.0
        };
        self.simulation.accumulator += delta;
        let wanted = (self.simulation.accumulator * 240.0 + 1e-3).floor();
        if !wanted.is_finite() || wanted <= 0.0 {
            return StepReport::default();
        }
        let steps = (wanted as u32).min(MAX_WORLDSTEPS_PER_FRAME);
        if steps == MAX_WORLDSTEPS_PER_FRAME {
            self.simulation.accumulator = 0.0;
        } else {
            self.simulation.accumulator =
                (self.simulation.accumulator - steps as f32 * BASE_TIMESTEP).max(0.0);
        }
        self.advance(steps)
    }

    /// Runs exactly `count` base worldsteps, clamped to the 16-step frame cap.
    ///
    /// Unlike [`World::step`], this does not read or modify the frame
    /// accumulator.
    pub fn step_worldsteps(&mut self, count: u32) -> StepReport {
        self.advance(count.min(MAX_WORLDSTEPS_PER_FRAME))
    }

    fn advance(&mut self, steps: u32) -> StepReport {
        let mut report = StepReport {
            worldsteps: steps,
            sim_delta: steps as f32 * BASE_TIMESTEP,
            ..StepReport::default()
        };
        if steps == 0 {
            return report;
        }
        self.refresh_assemblies();
        let mut bodies = solver::build_bodies(
            &self.parts,
            self.assemblies.assemblies(),
            &self.simulation.sleep,
            &self.simulation.woken,
            &self.groups,
        );
        self.apply_pending_wakes(&mut bodies);
        self.simulation.woken.clear();
        let part_body = self.part_body_index(&bodies);
        let terrain_body = if self
            .terrain
            .as_ref()
            .is_some_and(|terrain| terrain.can_collide || terrain.can_touch)
        {
            bodies.push(solver::static_terrain_body());
            Some(bodies.len() - 1)
        } else {
            None
        };
        if !self.simulation.silent.is_empty() {
            self.silent_touch_sync(&mut bodies, &part_body);
        }
        let no_collision = self.no_collision_pairs();
        let gravity = Vector3::new(0.0, -self.simulation.gravity, 0.0);
        let adaptive =
            self.simulation.resolved_stepping_method() == PhysicsSteppingMethod::Adaptive;
        for _ in 0..steps {
            self.simulation.worldstep += 1;
            self.simulation.sim_time += BASE_TIMESTEP;
            let mut bounds = solver::part_bounds(&bodies);
            let part_pairs = solver::bound_pairs(&mut bounds, CONTACT_TOLERANCE);
            let pairs = solver::evaluate_pairs(
                &bodies,
                &part_body,
                &part_pairs,
                &self.groups,
                &no_collision,
                self.simulation.touches_use_collision_groups,
            );
            let mut contacts = solver::build_contacts(&bodies, &pairs);
            if let (Some(collider), Some(static_body)) = (self.terrain.as_ref(), terrain_body) {
                contacts.extend(build_terrain_contacts(
                    &bodies,
                    static_body,
                    collider,
                    &self.groups,
                ));
            }
            wake_from_contacts(&mut bodies, &pairs);
            let prepared = solver::prepare_constraints(
                &self.constraints,
                &self.attachments,
                &bodies,
                &part_body,
            );
            self.update_constraint_activity(&prepared);
            let delta = if adaptive {
                mechanism_delta(
                    &bodies,
                    &prepared,
                    &pairs,
                    self.simulation.worldstep,
                    &self.simulation.island_rates,
                )
            } else {
                vec![BASE_TIMESTEP; bodies.len()]
            };
            for (body, dt) in bodies.iter_mut().zip(delta.iter()) {
                body.active = *dt > 0.0;
            }
            let mut impulses = vec![ConstraintImpulse::default(); prepared.len()];
            for (record, constraint) in impulses.iter_mut().zip(prepared.iter()) {
                record.delta = delta[constraint.body0];
            }
            solver::apply_forces(&mut bodies, &prepared, gravity, &delta, &mut impulses);
            solver::solve_iterations(&mut bodies, &mut contacts, &prepared, &mut impulses);
            self.simulation.constraint_impulses.clear();
            for (constraint, record) in prepared.iter().zip(impulses.iter()) {
                self.simulation
                    .constraint_impulses
                    .insert(constraint.id, *record);
            }
            solver::integrate(&mut bodies, &delta);
            solver::project_constraints(&mut bodies, &prepared);
            solver::correct_contacts(&mut bodies, &contacts);
            for body in bodies.iter_mut() {
                body.active = true;
            }
            update_touch(
                &mut self.simulation,
                &bodies,
                &pairs,
                &mut report.touch_events,
            );
            if let (Some(collider), Some(static_body)) = (self.terrain.as_ref(), terrain_body) {
                update_terrain_touch(
                    &mut self.simulation,
                    &bodies,
                    static_body,
                    collider,
                    &self.groups,
                    &mut report.touch_events,
                );
            }
            update_sleep(&mut bodies, &prepared, &delta);
        }
        let mut records = BTreeMap::new();
        for body in &bodies {
            let key: Box<[PartId]> = body.parts.iter().map(|slot| slot.id).collect();
            records.insert(
                key,
                SleepRecord {
                    state: body.state,
                    still_time: body.still_time,
                    previous_linear: body.previous_linear,
                    previous_angular: body.previous_angular,
                    initialized: body.initialized,
                },
            );
        }
        self.simulation.sleep = records;
        solver::write_bodies(&bodies, &mut self.parts);
        self.mark_spatial();
        report.fell = self.remove_fallen_parts();
        report
    }

    fn apply_pending_wakes(&self, bodies: &mut [solver::Body]) {
        if self.simulation.woken.is_empty() {
            return;
        }
        for body in bodies.iter_mut() {
            if body
                .parts
                .iter()
                .any(|part| self.simulation.woken.contains(&part.id))
            {
                wake(body);
            }
        }
    }

    fn part_body_index(&self, bodies: &[solver::Body]) -> Vec<Option<usize>> {
        let mut index = vec![None; self.parts.len()];
        for (body_index, body) in bodies.iter().enumerate() {
            for slot in &body.parts {
                index[slot.id.slot()] = Some(body_index);
            }
        }
        index
    }

    fn no_collision_pairs(&self) -> BTreeSet<(PartId, PartId)> {
        let mut pairs = BTreeSet::new();
        for constraint in self.no_collision.iter().flatten() {
            if !constraint.enabled {
                continue;
            }
            let (low, high) = if constraint.part0 < constraint.part1 {
                (constraint.part0, constraint.part1)
            } else {
                (constraint.part1, constraint.part0)
            };
            pairs.insert((low, high));
        }
        pairs
    }

    fn update_constraint_activity(&mut self, prepared: &[PreparedConstraint]) {
        let active: BTreeSet<ConstraintId> =
            prepared.iter().map(|constraint| constraint.id).collect();
        for constraint in self.constraints.iter_mut().flatten() {
            constraint.active = active.contains(&constraint.id);
        }
    }

    fn silent_touch_sync(&mut self, bodies: &mut [solver::Body], part_body: &[Option<usize>]) {
        let silent = std::mem::take(&mut self.simulation.silent);
        self.simulation
            .touch
            .retain(|(first, second), _| !silent.contains(first) && !silent.contains(second));
        let no_collision = self.no_collision_pairs();
        let mut bounds = solver::part_bounds(bodies);
        let part_pairs = solver::bound_pairs(&mut bounds, CONTACT_TOLERANCE);
        let webs = solver::evaluate_pairs(
            bodies,
            part_body,
            &part_pairs,
            &self.groups,
            &no_collision,
            self.simulation.touches_use_collision_groups,
        );
        for pair in webs {
            if !silent.contains(&pair.first) && !silent.contains(&pair.second) {
                continue;
            }
            if !pair.touch {
                continue;
            }
            let key = (pair.first, pair.second);
            self.simulation.touch.insert(
                key,
                TouchPair {
                    touching: pair.manifold.is_some(),
                    outstanding: false,
                },
            );
        }
    }

    fn remove_fallen_parts(&mut self) -> Vec<PartId> {
        if !self.simulation.fall_height_enabled {
            return Vec::new();
        }
        let plane = self.simulation.fallen_parts_destroy_height;
        let fallen: Vec<PartId> = self
            .parts
            .iter()
            .flatten()
            .filter(|part| part.cframe.position().y < plane)
            .map(|part| part.id)
            .collect();
        for part in &fallen {
            self.remove_part(*part);
        }
        fallen
    }

    /// Wakes every assembly in the world.
    pub fn wake_all(&mut self) {
        for part in self.parts.iter().flatten() {
            self.simulation.woken.insert(part.id);
        }
        for record in self.simulation.sleep.values_mut() {
            record.state = SleepState::Awake;
            record.still_time = 0.0;
            record.initialized = false;
        }
    }
}

/// Builds the contact constraints of every part against the terrain mesh.
fn build_terrain_contacts(
    bodies: &[solver::Body],
    static_body: usize,
    collider: &crate::terrain::TerrainCollider,
    groups: &crate::collision::CollisionGroups,
) -> Vec<solver::ContactConstraint> {
    if !collider.can_collide {
        return Vec::new();
    }
    let terrain_slot = groups.slot_of(&collider.collision_group);
    let mut contacts = Vec::new();
    for (body_index, body) in bodies.iter().enumerate() {
        if body_index == static_body || body.anchored {
            continue;
        }
        for (slot_index, slot) in body.parts.iter().enumerate() {
            if !slot.can_collide || !groups.slots_collidable(slot.group_slot, terrain_slot) {
                continue;
            }
            let shape = body.part_shape(slot_index);
            for contact in collider.contacts(&shape) {
                if contact.manifold.is_empty() {
                    continue;
                }
                let material = contact.material.defaults();
                let friction = crate::material::blended_friction(&slot.properties, &material);
                let restitution = crate::material::blended_elasticity(&slot.properties, &material);
                contacts.push(solver::build_static_contact(
                    bodies,
                    body_index,
                    static_body,
                    friction,
                    restitution,
                    &contact.manifold,
                ));
            }
        }
    }
    contacts
}

/// Updates the per-part terrain touch state and emits the transitions.
fn update_terrain_touch(
    simulation: &mut Simulation,
    bodies: &[solver::Body],
    static_body: usize,
    collider: &crate::terrain::TerrainCollider,
    groups: &crate::collision::CollisionGroups,
    events: &mut Vec<TouchEvent>,
) {
    let mut touching = BTreeSet::new();
    if collider.can_touch {
        let terrain_slot = groups.slot_of(&collider.collision_group);
        for (body_index, body) in bodies.iter().enumerate() {
            if body_index == static_body {
                continue;
            }
            for (slot_index, slot) in body.parts.iter().enumerate() {
                if !slot.can_touch || !groups.slots_collidable(slot.group_slot, terrain_slot) {
                    continue;
                }
                if collider.touches(&body.part_shape(slot_index)) {
                    touching.insert(slot.id);
                }
            }
        }
    }
    for (part, was) in &simulation.terrain_touch {
        if *was && !touching.contains(part) {
            events.push(TouchEvent {
                kind: TouchKind::TouchEnded,
                part: *part,
                other: crate::terrain::TERRAIN_PART_ID,
            });
        }
    }
    for part in &touching {
        let previous = simulation.terrain_touch.get(part).copied().unwrap_or(false);
        if !previous {
            events.push(TouchEvent {
                kind: TouchKind::Touched,
                part: *part,
                other: crate::terrain::TERRAIN_PART_ID,
            });
        }
    }
    simulation.terrain_touch = touching.into_iter().map(|part| (part, true)).collect();
}

fn wake(body: &mut solver::Body) {
    body.state = SleepState::Awake;
    body.still_time = 0.0;
    body.previous_linear = body.linear;
    body.previous_angular = body.angular;
    body.initialized = true;
}

fn wake_from_contacts(bodies: &mut [solver::Body], pairs: &[solver::PairContact]) {
    for pair in pairs {
        if pair.manifold.is_none() || pair.body0 == pair.body1 {
            continue;
        }
        let first_speed = bodies[pair.body0].motion_speed();
        let second_speed = bodies[pair.body1].motion_speed();
        if bodies[pair.body0].state != SleepState::Awake
            && bodies[pair.body1].state == SleepState::Awake
            && second_speed > solver::WAKE_CONTACT_SPEED
        {
            wake(&mut bodies[pair.body0]);
        }
        if bodies[pair.body1].state != SleepState::Awake
            && bodies[pair.body0].state == SleepState::Awake
            && first_speed > solver::WAKE_CONTACT_SPEED
        {
            wake(&mut bodies[pair.body1]);
        }
    }
}

fn update_sleep(bodies: &mut [solver::Body], constraints: &[PreparedConstraint], delta: &[f32]) {
    let mut actuated = vec![false; bodies.len()];
    for constraint in constraints {
        if !constraint.actuated {
            continue;
        }
        actuated[constraint.body0] = true;
        if let Some(second) = constraint.body1 {
            actuated[second] = true;
        }
    }
    for (index, body) in bodies.iter_mut().enumerate() {
        if body.anchored {
            body.state = SleepState::Sleeping;
            body.linear = Vector3::ZERO;
            body.angular = Vector3::ZERO;
            continue;
        }
        let dt = delta[index];
        if body.state == SleepState::Sleeping {
            body.linear = Vector3::ZERO;
            body.angular = Vector3::ZERO;
            body.still_time = solver::SLEEP_DWELL_SECONDS;
            body.previous_linear = Vector3::ZERO;
            body.previous_angular = Vector3::ZERO;
            body.initialized = true;
            continue;
        }
        let mut linear_acceleration = 0.0;
        let mut rotational_acceleration = 0.0;
        if body.initialized && dt > 0.0 {
            linear_acceleration = (body.linear - body.previous_linear).magnitude() / dt;
            rotational_acceleration =
                (body.angular - body.previous_angular).magnitude() * body.radius / dt;
        }
        if body.state == SleepState::SleepChecking
            && (linear_acceleration > solver::WAKE_ACCELERATION
                || rotational_acceleration > solver::WAKE_ACCELERATION)
        {
            wake(body);
        }
        let (linear_threshold, rotational_threshold) = if actuated[index] {
            (
                solver::SLEEP_LINEAR_VELOCITY * 0.5,
                solver::SLEEP_ROTATIONAL_VELOCITY * 0.5,
            )
        } else {
            (
                solver::SLEEP_LINEAR_VELOCITY,
                solver::SLEEP_ROTATIONAL_VELOCITY,
            )
        };
        if body.state == SleepState::Awake {
            let stationary = body.linear_speed() <= linear_threshold
                && body.point_speed() <= rotational_threshold
                && linear_acceleration <= solver::SLEEP_LINEAR_ACCELERATION
                && rotational_acceleration <= solver::SLEEP_ROTATIONAL_ACCELERATION;
            if stationary && dt > 0.0 {
                body.still_time += dt;
            } else if !stationary {
                body.still_time = 0.0;
            }
            if body.still_time >= solver::SLEEP_DWELL_SECONDS {
                body.state = SleepState::Sleeping;
                body.linear = Vector3::ZERO;
                body.angular = Vector3::ZERO;
            }
        }
        body.previous_linear = body.linear;
        body.previous_angular = body.angular;
        body.initialized = true;
    }

    // Neighbour rules over the constraint graph.
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); bodies.len()];
    for constraint in constraints {
        if let Some(second) = constraint.body1
            && second != constraint.body0
        {
            adjacency[constraint.body0].push(second);
            adjacency[second].push(constraint.body0);
        }
    }
    for index in 0..bodies.len() {
        let state = bodies[index].state;
        if state == SleepState::Awake || bodies[index].anchored {
            continue;
        }
        let mut awake_neighbour = false;
        let mut fast_neighbour = false;
        let mut sleeping_neighbour = false;
        for neighbour in &adjacency[index] {
            let other = &bodies[*neighbour];
            match other.state {
                SleepState::Awake => {
                    awake_neighbour = true;
                    if other.linear_speed() > solver::SLEEP_NEIGHBOUR_LINEAR_VELOCITY
                        || other.point_speed() > solver::SLEEP_NEIGHBOUR_ROTATIONAL_VELOCITY
                    {
                        fast_neighbour = true;
                    }
                }
                SleepState::Sleeping | SleepState::SleepChecking => sleeping_neighbour = true,
            }
        }
        if awake_neighbour {
            if fast_neighbour {
                wake(&mut bodies[index]);
            } else if bodies[index].state == SleepState::Sleeping {
                bodies[index].state = SleepState::SleepChecking;
            }
        } else if sleeping_neighbour && bodies[index].state == SleepState::SleepChecking {
            bodies[index].state = SleepState::Sleeping;
        }
    }
}

fn update_touch(
    simulation: &mut Simulation,
    bodies: &[solver::Body],
    pairs: &[solver::PairContact],
    events: &mut Vec<TouchEvent>,
) {
    let mut visited = BTreeSet::new();
    for pair in pairs {
        let key = (pair.first, pair.second);
        visited.insert(key);
        let previous = simulation.touch.get(&key).copied().unwrap_or_default();
        if !pair.touch {
            simulation.touch.remove(&key);
            continue;
        }
        let touching = pair.manifold.is_some();
        let mut state = TouchPair {
            touching,
            outstanding: previous.outstanding,
        };
        if touching && !previous.touching {
            emit_touch(events, TouchKind::Touched, pair.first, pair.second);
            state.outstanding = true;
        }
        simulation.touch.insert(key, state);
    }
    let live: BTreeSet<PartId> = bodies
        .iter()
        .flat_map(|body| body.parts.iter().map(|slot| slot.id))
        .collect();
    let stale: Vec<(PartId, PartId)> = simulation
        .touch
        .keys()
        .copied()
        .filter(|key| !visited.contains(key))
        .collect();
    for key in stale {
        let state = simulation.touch.remove(&key).unwrap_or_default();
        let both_live = live.contains(&key.0) && live.contains(&key.1);
        if both_live && state.outstanding {
            emit_touch(events, TouchKind::TouchEnded, key.0, key.1);
        }
    }
}

fn emit_touch(events: &mut Vec<TouchEvent>, kind: TouchKind, first: PartId, second: PartId) {
    events.push(TouchEvent {
        kind,
        part: first,
        other: second,
    });
    events.push(TouchEvent {
        kind,
        part: second,
        other: first,
    });
}

fn mechanism_delta(
    bodies: &[solver::Body],
    constraints: &[PreparedConstraint],
    pairs: &[solver::PairContact],
    worldstep: u64,
    rates: &BTreeMap<PartId, SolverRate>,
) -> Vec<f32> {
    let mut parent: Vec<usize> = (0..bodies.len()).collect();
    fn find(parent: &mut [usize], index: usize) -> usize {
        let mut root = index;
        while parent[root] != root {
            root = parent[root];
        }
        let mut current = index;
        while parent[current] != current {
            let next = parent[current];
            parent[current] = root;
            current = next;
        }
        root
    }
    for constraint in constraints {
        if let Some(second) = constraint.body1 {
            let first_root = find(&mut parent, constraint.body0);
            let second_root = find(&mut parent, second);
            if first_root != second_root {
                parent[second_root] = first_root;
            }
        }
    }
    for pair in pairs {
        if pair.manifold.is_some() && pair.body0 != pair.body1 {
            let first_root = find(&mut parent, pair.body0);
            let second_root = find(&mut parent, pair.body1);
            if first_root != second_root {
                parent[second_root] = first_root;
            }
        }
    }
    let mut component_divisor: Vec<u64> = vec![u64::MAX; bodies.len()];
    for (index, body) in bodies.iter().enumerate() {
        let mut divisor = u64::MAX;
        for slot in &body.parts {
            divisor = divisor.min(
                rates
                    .get(&slot.id)
                    .copied()
                    .unwrap_or(SolverRate::Hz240)
                    .divisor(),
            );
        }
        let root = find(&mut parent, index);
        component_divisor[root] = component_divisor[root].min(divisor.max(1));
    }
    bodies
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let root = find(&mut parent, index);
            let divisor = component_divisor[root].max(1);
            if worldstep.is_multiple_of(divisor) {
                divisor as f32 * BASE_TIMESTEP
            } else {
                0.0
            }
        })
        .collect()
}

/// The live links of a constraint: its two world frames, its two parts and its
/// class.
type ConstraintLinkState = (
    CFrame,
    Option<CFrame>,
    PartId,
    Option<PartId>,
    ConstraintKind,
);

/// The constraint link state used by the activity accessors.
fn constraint_links(world: &mut World, id: ConstraintId) -> Option<ConstraintLinkState> {
    world.refresh_assemblies();
    let (kind, attachment0, attachment1) = {
        let constraint = world.constraint(id)?;
        (
            constraint.kind(),
            constraint.attachment0(),
            constraint.attachment1(),
        )
    };
    let attachment0 = world.attachment(attachment0?)?;
    let part0 = attachment0.part();
    let frame0 = attachment0.world_cframe(world.part(part0)?.cframe());
    let second = match attachment1 {
        Some(id) => {
            let attachment = world.attachment(id)?;
            let part = attachment.part();
            Some((attachment.world_cframe(world.part(part)?.cframe()), part))
        }
        None => None,
    };
    let (frame1, part1) = match second {
        Some((frame, part)) => (Some(frame), Some(part)),
        None => (None, None),
    };
    let root0 = world.assembly_of(part0).map(Assembly::root);
    let root1 = part1.and_then(|part| world.assembly_of(part).map(Assembly::root));
    if root1.is_some() && root0 == root1 {
        return None;
    }
    if kind.needs_second_attachment() && frame1.is_none() {
        return None;
    }
    Some((frame0, frame1, part0, part1, kind))
}

impl World {
    /// Adds an attachment frame to a part.
    pub fn add_attachment(&mut self, part: PartId, cframe: CFrame) -> Option<AttachmentId> {
        self.part(part)?;
        let id = AttachmentId::from_raw(self.attachments.len() as u32);
        self.attachments
            .push(Some(Attachment::new(id, part, cframe)));
        Some(id)
    }

    /// The attachment with the given id.
    pub fn attachment(&self, id: AttachmentId) -> Option<&Attachment> {
        self.attachments
            .get(id.raw() as usize)
            .and_then(Option::as_ref)
    }

    /// Every live attachment, in id order.
    pub fn attachments(&self) -> impl Iterator<Item = &Attachment> {
        self.attachments.iter().filter_map(Option::as_ref)
    }

    /// Replaces an attachment's frame relative to its part.
    ///
    /// A bone's animated transform is written through the same setter. The
    /// write wakes the owning assembly.
    pub fn set_attachment_cframe(&mut self, id: AttachmentId, cframe: CFrame) -> bool {
        let Some(attachment) = self
            .attachments
            .get_mut(id.raw() as usize)
            .and_then(Option::as_mut)
        else {
            return false;
        };
        attachment.cframe = cframe;
        let part = attachment.part;
        self.wake_part(part);
        true
    }

    /// Removes an attachment and every constraint that links it.
    pub fn remove_attachment(&mut self, id: AttachmentId) -> bool {
        let Some(slot) = self.attachments.get_mut(id.raw() as usize) else {
            return false;
        };
        let removed = slot.take();
        let Some(removed) = removed else {
            return false;
        };
        self.wake_part(removed.part());
        for constraint in self.constraints.iter_mut().flatten() {
            if constraint.attachment0() == Some(id) || constraint.attachment1() == Some(id) {
                constraint.enabled = false;
            }
        }
        true
    }

    /// Adds a constraint.
    pub fn add_constraint(&mut self, desc: &ConstraintDesc) -> Option<ConstraintId> {
        if let Some(attachment) = desc.attachment0 {
            self.attachment(attachment)?;
        }
        if let Some(attachment) = desc.attachment1 {
            self.attachment(attachment)?;
        }
        let id = ConstraintId::from_raw(self.constraints.len() as u32);
        self.constraints.push(Some(Constraint::new(id, desc)));
        self.wake_constraint_parts(desc.attachment0, desc.attachment1);
        Some(id)
    }

    /// The constraint with the given id.
    pub fn constraint(&self, id: ConstraintId) -> Option<&Constraint> {
        self.constraints
            .get(id.raw() as usize)
            .and_then(Option::as_ref)
    }

    /// The constraint with the given id, mutably.
    pub fn constraint_mut(&mut self, id: ConstraintId) -> Option<&mut Constraint> {
        let (first, second) = {
            let constraint = self.constraints.get(id.raw() as usize)?.as_ref()?;
            (constraint.attachment0(), constraint.attachment1())
        };
        self.wake_attachments(first, second);
        self.constraints
            .get_mut(id.raw() as usize)
            .and_then(Option::as_mut)
    }

    /// Every live constraint, in id order.
    pub fn constraints(&self) -> impl Iterator<Item = &Constraint> {
        self.constraints.iter().filter_map(Option::as_ref)
    }

    /// Removes a constraint.
    pub fn remove_constraint(&mut self, id: ConstraintId) -> bool {
        let Some(slot) = self.constraints.get_mut(id.raw() as usize) else {
            return false;
        };
        slot.take().is_some()
    }

    /// Enables or disables a constraint.
    pub fn set_constraint_enabled(&mut self, id: ConstraintId, enabled: bool) -> bool {
        let links = {
            let Some(constraint) = self.constraint(id) else {
                return false;
            };
            (constraint.attachment0(), constraint.attachment1())
        };
        self.wake_attachments(links.0, links.1);
        if let Some(constraint) = self
            .constraints
            .get_mut(id.raw() as usize)
            .and_then(Option::as_mut)
        {
            constraint.enabled = enabled;
            return true;
        }
        false
    }

    /// The impulse the constraint applied during the most recent worldstep.
    ///
    /// The record is rebuilt on every worldstep, so a constraint that was not
    /// active, was disabled or has never been stepped reports `None`. The
    /// position projection passes that remove penetration are not impulses
    /// and are not included.
    pub fn constraint_impulse(&self, id: ConstraintId) -> Option<ConstraintImpulse> {
        self.simulation.constraint_impulses.get(&id).copied()
    }

    /// Whether a constraint would currently be active.
    pub fn constraint_active(&mut self, id: ConstraintId) -> bool {
        let enabled = self.constraint(id).is_some_and(Constraint::enabled);
        enabled && constraint_links(self, id).is_some()
    }

    /// A hinge's `CurrentAngle` in degrees.
    pub fn constraint_current_angle(&mut self, id: ConstraintId) -> Option<f32> {
        let (first, second, _, _, kind) = constraint_links(self, id)?;
        let second = second?;
        if !matches!(kind, ConstraintKind::Hinge(_)) {
            return None;
        }
        Some(solver::hinge_angle(solver::relative_rotation_frames(first, second)).to_degrees())
    }

    /// A prismatic constraint's `CurrentPosition` in studs.
    pub fn constraint_current_position(&mut self, id: ConstraintId) -> Option<f32> {
        let (first, second, _, _, kind) = constraint_links(self, id)?;
        let second = second?;
        if !matches!(kind, ConstraintKind::Prismatic(_)) {
            return None;
        }
        Some((second.position() - first.position()).dot(first.right_vector()))
    }

    /// A distance constraint's `CurrentDistance` in studs.
    pub fn constraint_current_distance(&mut self, id: ConstraintId) -> Option<f32> {
        let (first, second, _, _, kind) = constraint_links(self, id)?;
        let second = second?;
        if !matches!(
            kind,
            ConstraintKind::Rope(_) | ConstraintKind::Rod(_) | ConstraintKind::Spring(_)
        ) {
            return None;
        }
        Some((second.position() - first.position()).magnitude())
    }

    /// The number of parts whose assembly is awake.
    pub fn num_awake_parts(&mut self) -> usize {
        self.refresh_assemblies();
        let mut count = 0;
        for assembly in self.assemblies.assemblies() {
            if assembly.anchored() {
                continue;
            }
            let key: Box<[PartId]> = assembly.parts().into();
            let state = self
                .simulation
                .sleep
                .get(&key)
                .map_or(SleepState::Awake, |record| record.state);
            if state == SleepState::Awake {
                count += assembly.parts().len();
            }
        }
        count
    }

    /// The sleep state of the assembly that contains `part`.
    pub fn sleep_state(&mut self, part: PartId) -> Option<SleepState> {
        self.refresh_assemblies();
        let assembly = self.assembly_of(part)?;
        if assembly.anchored() {
            return Some(SleepState::Sleeping);
        }
        let key: Box<[PartId]> = assembly.parts().into();
        Some(
            self.simulation
                .sleep
                .get(&key)
                .map_or(SleepState::Awake, |record| record.state),
        )
    }

    /// The currently touching parts of `part`, in ascending id order.
    ///
    /// The legacy `GetTouchingParts` rule: the other part must have
    /// `CanCollide`, the pair must not be filtered by an active
    /// `NoCollisionConstraint`, and neither `CanTouch` nor
    /// `TouchesUseCollisionGroups` is consulted.
    pub fn get_touching_parts(&mut self, part: PartId) -> Vec<PartId> {
        self.refresh_assemblies();
        let Some(shape) = self
            .part(part)
            .filter(|part| part.can_collide())
            .map(Part::collision_shape)
        else {
            return Vec::new();
        };
        let own_root = self.assembly_of(part).map(Assembly::root);
        let filtered: BTreeSet<(PartId, PartId)> = self.no_collision_pairs();
        let candidates: Vec<(PartId, crate::solid::CollisionShape)> = self
            .parts
            .iter()
            .flatten()
            .filter(|other| other.id != part && other.can_collide())
            .map(|other| (other.id, other.collision_shape()))
            .collect();
        let mut touching = Vec::new();
        for (other, other_shape) in candidates {
            let other_root = self.assembly_of(other).map(Assembly::root);
            if own_root.is_some() && own_root == other_root {
                continue;
            }
            if filtered.contains(&(part.min(other), part.max(other))) {
                continue;
            }
            if crate::contact::manifold(&shape, &other_shape, CONTACT_TOLERANCE).is_some() {
                touching.push(other);
            }
        }
        touching
    }

    fn wake_attachments(&mut self, first: Option<AttachmentId>, second: Option<AttachmentId>) {
        for attachment in [first, second].into_iter().flatten() {
            if let Some(attachment) = self.attachment(attachment) {
                self.simulation.woken.insert(attachment.part());
            }
        }
    }

    fn wake_constraint_parts(&mut self, first: Option<AttachmentId>, second: Option<AttachmentId>) {
        self.wake_attachments(first, second);
    }

    pub(crate) fn wake_part(&mut self, part: PartId) {
        self.simulation.woken.insert(part);
    }

    pub(crate) fn mark_silent(&mut self, part: PartId) {
        self.simulation.silent.insert(part);
    }

    pub(crate) fn clear_touch_for(&mut self, part: PartId) {
        self.simulation
            .touch
            .retain(|(first, second), _| *first != part && *second != part);
        self.simulation.terrain_touch.remove(&part);
    }
}

impl World {
    /// Rebalances the velocities of an assembly whose parts no longer share
    /// one velocity, which happens when a rigid joint merges previously
    /// separate assemblies.
    ///
    /// Each group of parts carrying the same old velocity contributes its
    /// mass, centre of mass, world inertia and linear/angular momentum about
    /// the new centre of mass. The merged linear velocity is mass-weighted and
    /// the merged angular velocity is the inertia-weighted mean, the canonical
    /// merge of Decision 3.5.5. A split leaves each new assembly with its old
    /// velocity because all of its parts still share one. An unchanged
    /// assembly is skipped, so the operation is idempotent.
    pub(crate) fn blend_assembly_velocities(&mut self) {
        let mut plans: Vec<(Vec<PartId>, Vector3, Vector3)> = Vec::new();
        for assembly in self.assemblies.assemblies() {
            if assembly.anchored() {
                continue;
            }
            let mut groups: Vec<(Vector3, Vector3, f32, Vector3, crate::mat3::Mat3)> = Vec::new();
            for id in assembly.parts() {
                let Some(part) = self.parts[id.slot()].as_ref() else {
                    continue;
                };
                let weight = if *id == assembly.root() || !part.massless {
                    part.mass()
                } else {
                    0.0
                };
                if weight <= 0.0 {
                    continue;
                }
                let com = part.world_center_of_mass();
                let inertia = part
                    .inertia()
                    .rotated(crate::mat3::Mat3::from_cframe(part.cframe().rotation()));
                if let Some(group) = groups.iter_mut().find(|group| {
                    group.0 == part.linear_velocity && group.1 == part.angular_velocity
                }) {
                    group.2 += weight;
                    group.3 = group.3 + com * weight;
                    group.4 = group.4 + inertia;
                } else {
                    groups.push((
                        part.linear_velocity,
                        part.angular_velocity,
                        weight,
                        com * weight,
                        inertia,
                    ));
                }
            }
            if groups.len() <= 1 {
                continue;
            }
            let mut total_mass = 0.0;
            let mut linear = Vector3::ZERO;
            let mut groups_final: Vec<(Vector3, Vector3, f32, Vector3, crate::mat3::Mat3)> =
                Vec::with_capacity(groups.len());
            for (velocity, angular, mass, weighted_com, own_inertia) in groups {
                total_mass += mass;
                linear = linear + velocity * mass;
                groups_final.push((velocity, angular, mass, weighted_com / mass, own_inertia));
            }
            if total_mass <= 0.0 {
                continue;
            }
            linear = linear / total_mass;
            let center = assembly.center_of_mass();
            let mut momentum = Vector3::ZERO;
            for (_, angular, mass, com, own_inertia) in &groups_final {
                let shifted = *own_inertia + crate::mat3::Mat3::parallel_axis(*mass, *com - center);
                momentum = momentum + shifted * *angular + (*com - center).cross(linear * *mass);
            }
            let angular = assembly
                .inertia()
                .inverse()
                .map_or(Vector3::ZERO, |inverse| inverse * momentum);
            plans.push((assembly.parts().to_vec(), linear, angular));
        }
        for (parts, linear, angular) in plans {
            for id in parts {
                if let Some(part) = self.parts[id.slot()].as_mut() {
                    part.linear_velocity = linear;
                    part.angular_velocity = angular;
                }
            }
        }
    }
}

/// The angle of a hinge between two attachment frames, in degrees.
///
/// This free helper mirrors [`World::constraint_current_angle`] for callers
/// that already hold both frames.
pub fn hinge_angle_degrees(first: CFrame, second: CFrame) -> f32 {
    solver::hinge_angle(solver::relative_rotation_frames(first, second)).to_degrees()
}
