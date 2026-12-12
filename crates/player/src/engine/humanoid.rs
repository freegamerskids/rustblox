//! The `Humanoid` controller, character lifecycle and player spawning.
//!
//! [`CharacterSystem`] is the engine side of the character spec
//! (`docs/spec/humanoid-character.md`). It runs at the frame's physics row:
//! it applies the kinematic move request and jump impulse before the physics
//! integration, then reads the post-step sensors, evaluates the state machine
//! and corrects the standing height. [`CharacterSystem`] also implements
//! `rbx-script`'s `CharacterService`, so script calls land on the same runtime
//! state.
//!
//! The system owns no renderer, camera or input state. The default rig is
//! built by [`super::character`]; the procedural animator and the default
//! camera are later consumers of the same runtime through
//! [`CharacterSystem::state_of`] and the ordinary joint instances.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_physics::PartId;
use rbx_script::{
    AvatarInfoValue, CharacterError, CharacterService, DescriptionFields, EventArg, PhysicsStep,
    PhysicsStepOutput, PropertyOutcome, PropertyWrite, QueryFilter, ScriptContextKind,
    SignalEmission, SignalTarget, WorldRaycastResult,
};
use rbx_variant::{EnumValue, Ref, Variant};

use super::avatar::{self, AvatarHost};
use super::character::state;
use super::character::{self, CharacterConfig, SpawnFrame};
use super::physics::PhysicsWorldProvider;
use super::terrain::TerrainEngine;

/// Material enum value of `Air`.
const MATERIAL_AIR: u32 = 1792;

/// Tolerance for a state timer that must expire exactly on a worldstep.
const TIMER_EPSILON: f64 = 1.0e-9;

/// Humanoid properties a script may not write.
const READ_ONLY_HUMANOID: [&str; 8] = [
    "FloorMaterial",
    "LeftLeg",
    "MoveDirection",
    "RightLeg",
    "RootPart",
    "SeatPart",
    "Torso",
    "WalkDirection",
];

/// One active `MoveTo` operation.
#[derive(Debug, Clone)]
struct MoveToState {
    /// The effective goal.
    goal: Vector3,
    /// The follow part, when the goal is part-relative.
    part: Option<Ref>,
    /// The goal in the part's object space.
    object_point: Vector3,
    /// Simulated time the call started.
    started: f64,
}

/// The per-Humanoid runtime the controller owns.
#[derive(Debug, Clone)]
struct HumanoidRuntime {
    model: Option<Ref>,
    root: Option<Ref>,
    part_id: Option<PartId>,
    state: u32,
    state_started: f64,
    enabled: [bool; state::MAX],
    move_direction: Vector3,
    move_magnitude: f32,
    move_to: Option<MoveToState>,
    grounded: bool,
    floor_line: f32,
    floor_material: u32,
    reported_running: f32,
    reported_swimming: f32,
    reported_climbing: f32,
    last_floor_velocity: Vector3,
    force_speed_report: bool,
    dead: bool,
    /// Whether the water sensor of `docs/spec/terrain.md` 3.8.4 sees water at
    /// the head this step.
    in_water: bool,
    /// The camera yaw a networked client asked the root to face, when its
    /// intent used camera-relative rotation.
    forced_yaw: Option<f32>,
}

impl Default for HumanoidRuntime {
    fn default() -> Self {
        let mut enabled = [true; state::MAX];
        enabled[0] = true;
        // The placeholder states can never be entered.
        enabled[state::RUNNING_NO_PHYSICS as usize] = false;
        enabled[state::STRAFING_NO_PHYSICS as usize] = false;
        enabled[state::NONE as usize] = false;
        enabled[state::MAX - 1] = false;
        Self {
            model: None,
            root: None,
            part_id: None,
            state: state::RUNNING,
            state_started: 0.0,
            enabled,
            move_direction: Vector3::ZERO,
            move_magnitude: 0.0,
            move_to: None,
            grounded: false,
            floor_line: 0.0,
            floor_material: MATERIAL_AIR,
            reported_running: 0.0,
            reported_swimming: 0.0,
            reported_climbing: 0.0,
            last_floor_velocity: Vector3::ZERO,
            force_speed_report: false,
            dead: false,
            in_water: false,
            forced_yaw: None,
        }
    }
}

/// The authoritative state a client observed for one replicated Humanoid.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ReplicatedHumanoid {
    state: u32,
    reported_state: u32,
    reported_running: f32,
    reported_swimming: f32,
    reported_climbing: f32,
    last_root: Option<Vector3>,
    velocity: Vector3,
}

/// A deterministic source for spawn spread and candidate selection.
#[derive(Debug)]
struct RandomSource {
    samples: VecDeque<f64>,
    state: u64,
}

impl RandomSource {
    fn new() -> Self {
        Self {
            samples: VecDeque::new(),
            state: 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// The next uniform sample in `[0, 1)`.
    fn next(&mut self) -> f64 {
        if let Some(sample) = self.samples.pop_front() {
            return sample.clamp(0.0, 1.0);
        }
        // xorshift64*: deterministic and adequate for spawn choices.
        let mut value = self.state;
        value ^= value >> 12;
        value ^= value << 25;
        value ^= value >> 27;
        self.state = value;
        let mixed = value.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((mixed >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

/// The result of a downward floor probe.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FloorProbe {
    /// No surface inside the probe length.
    Miss,
    /// A surface was hit.
    Hit {
        part: Ref,
        /// World-space Y of the hit point.
        top: f32,
        /// Contact normal's Y component.
        normal_y: f32,
        material: u32,
        position: Vector3,
    },
}

/// Deferred character work the host applies after dropping the controller
/// borrow and draining the frame's signals.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FinishActions {
    /// Characters to parent to `Workspace`.
    pub parents: Vec<Ref>,
    /// `(player, character)` links re-asserted after the character is
    /// parented, so replication can resolve the reference to the new model.
    pub character_links: Vec<(Ref, Ref)>,
    /// Joints to destroy after their death events were delivered.
    pub breaks: Vec<Ref>,
}

/// The client-side frame hook that resolves player characters from replicas.
///
/// It does not step the physics world: a client host receives the server's
/// poses. It only assigns `Player.Character` after the replicated model
/// exists and emits the matching lifecycle signals.
pub struct ClientCharacterHook {
    characters: Rc<RefCell<CharacterSystem>>,
}

impl ClientCharacterHook {
    /// Wraps the client's character system.
    pub fn new(characters: Rc<RefCell<CharacterSystem>>) -> Self {
        Self { characters }
    }
}

impl PhysicsStep for ClientCharacterHook {
    fn step(&mut self, sim_delta: f64, output: &mut PhysicsStepOutput) {
        self.characters
            .borrow_mut()
            .resolve_client_characters(output, sim_delta);
    }
}

/// One frame of local movement intent a client controller offers the server.
///
/// The sequence advances per emission. The fields are a snapshot, so the last
/// emission of a frame carries everything the frame's controller produced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MovementIntent {
    /// A monotonically increasing client sequence number.
    pub sequence: u32,
    /// World-space movement whose length is the requested speed fraction.
    pub movement: Vector3,
    /// Whether the controller wants to jump this frame.
    pub jump: bool,
    /// Whether `root_yaw` came from a camera-relative control mode.
    pub camera_relative: bool,
    /// The camera yaw the root should face.
    pub root_yaw: Option<f32>,
}

/// The state the character controller builds and drives.
pub struct CharacterSystem {
    dom: Rc<Dom>,
    physics: Rc<RefCell<PhysicsWorldProvider>>,
    kind: ScriptContextKind,
    config: CharacterConfig,
    time: f64,
    humans: HashMap<Ref, HumanoidRuntime>,
    replicated: HashMap<Ref, ReplicatedHumanoid>,
    players: HashSet<Ref>,
    respawns: HashMap<Ref, f64>,
    forcefields: Vec<(Ref, f64)>,
    pending_parents: Vec<Ref>,
    pending_character_links: Vec<(Ref, Ref)>,
    pending_breaks: Vec<Ref>,
    pending_signals: Vec<SignalEmission>,
    random: RandomSource,
    terrain: Option<Rc<RefCell<TerrainEngine>>>,
    intent_sink: Option<Box<dyn FnMut(MovementIntent)>>,
    intent_sequence: u32,
    intent_movement: Vector3,
    intent_jump: bool,
    intent_camera_relative: bool,
    intent_root_yaw: Option<f32>,
    character_scripts: Option<Rc<super::character_scripts::CharacterScriptsSource>>,
    avatar: Option<AvatarHost>,
    content: Option<super::assets::SharedContentHost>,
    applied_descriptions: HashMap<Ref, DescriptionFields>,
    pending_descriptions: HashMap<Ref, DescriptionFields>,
}

impl std::fmt::Debug for CharacterSystem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CharacterSystem")
            .field("kind", &self.kind)
            .field("time", &self.time)
            .field("humanoids", &self.humans.len())
            .field("players", &self.players.len())
            .field("pending_parents", &self.pending_parents.len())
            .finish_non_exhaustive()
    }
}

impl CharacterSystem {
    /// Supplies the default `Animate`/`Health` models for new characters.
    pub fn set_character_scripts(
        &mut self,
        source: Option<super::character_scripts::CharacterScriptsSource>,
    ) {
        self.character_scripts = source.map(Rc::new);
    }

    /// Creates the controller over a tree and its physics mirror.
    pub fn new(
        dom: Rc<Dom>,
        physics: Rc<RefCell<PhysicsWorldProvider>>,
        kind: ScriptContextKind,
    ) -> Self {
        Self {
            dom,
            physics,
            kind,
            config: CharacterConfig::default(),
            time: 0.0,
            humans: HashMap::new(),
            replicated: HashMap::new(),
            players: HashSet::new(),
            respawns: HashMap::new(),
            forcefields: Vec::new(),
            pending_parents: Vec::new(),
            pending_character_links: Vec::new(),
            pending_breaks: Vec::new(),
            pending_signals: Vec::new(),
            random: RandomSource::new(),
            terrain: None,
            intent_sink: None,
            intent_sequence: 0,
            intent_movement: Vector3::ZERO,
            intent_jump: false,
            intent_camera_relative: false,
            intent_root_yaw: None,
            character_scripts: None,
            avatar: None,
            content: None,
            applied_descriptions: HashMap::new(),
            pending_descriptions: HashMap::new(),
        }
    }

    /// Installs the avatar fetcher used for spawning players and the
    /// `Players` avatar methods.
    pub fn set_avatar_host(&mut self, mut host: AvatarHost) {
        if let Some(content) = &self.content {
            host.set_content(Rc::clone(content));
        }
        self.avatar = Some(host);
    }

    /// Installs the content backend used for avatar rigs and assets.
    pub fn set_content(&mut self, content: Option<super::assets::SharedContentHost>) {
        if let Some(host) = &mut self.avatar
            && let Some(content) = &content
        {
            host.set_content(Rc::clone(content));
        }
        self.content = content;
    }

    /// Installs the terrain value used by the swimming water sensor.
    pub fn set_terrain(&mut self, terrain: Rc<RefCell<TerrainEngine>>) {
        self.terrain = Some(terrain);
    }

    /// The numeric configuration in use.
    pub fn config(&self) -> &CharacterConfig {
        &self.config
    }

    /// Replaces the numeric configuration.
    pub fn set_config(&mut self, config: CharacterConfig) {
        self.config = config;
    }

    /// Supplies deterministic uniform samples for spawn selection and spread.
    pub fn set_random_samples(&mut self, samples: impl IntoIterator<Item = f64>) {
        self.random.samples = samples.into_iter().collect();
    }

    /// The current state of one Humanoid, if the controller tracks it.
    ///
    /// The authoritative host resolves the state from its runtime. A client
    /// host has no runtime for a remote character and resolves the replicated
    /// `Humanoid.NetworkHumanoidState` value instead, so procedural animation
    /// uses the server's state rather than inferring one from the pose.
    pub fn state_of(&self, humanoid: Ref) -> Option<u32> {
        // A client's runtime only records the local move request; it never
        // runs the state machine. The replicated value is authoritative.
        if self.kind == ScriptContextKind::Client
            && let Some(known) = self.replicated.get(&humanoid)
        {
            return Some(known.state);
        }
        self.humans
            .get(&humanoid)
            .map(|runtime| runtime.state)
            .or_else(|| self.replicated.get(&humanoid).map(|known| known.state))
    }

    /// Installs the client's movement-intent sink.
    ///
    /// Only a client host needs one. It receives one snapshot per local
    /// controller emission; the game host forwards the newest snapshot to the
    /// server as the client's `CharacterIntent`.
    pub(crate) fn set_intent_sink(&mut self, sink: Box<dyn FnMut(MovementIntent)>) {
        self.intent_sink = Some(sink);
    }

    /// Records the camera-relative facing a client controller produced.
    pub(crate) fn record_intent_rotation(&mut self, camera_relative: bool, root_yaw: Option<f32>) {
        if self.kind != ScriptContextKind::Client {
            return;
        }
        self.intent_camera_relative = camera_relative;
        self.intent_root_yaw = if camera_relative { root_yaw } else { None };
        self.emit_intent();
    }

    /// Applies the controller's jump request.
    ///
    /// The client records the request for the server as well as writing the
    /// local `Jump` property; the authoritative host consumes the property in
    /// its next pre-step exactly as it does for a script write.
    pub(crate) fn humanoid_request_jump(
        &mut self,
        humanoid: Ref,
        requested: bool,
    ) -> Result<(), CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Err(CharacterError::InvalidArgument(
                "Jump expects a live Humanoid".to_owned(),
            ));
        };
        if self.kind == ScriptContextKind::Client {
            self.intent_jump = requested;
            self.emit_intent();
        }
        self.set_bool(&instance, "Jump", requested);
        Ok(())
    }

    /// Applies one validated network intent to the authoritative runtime.
    ///
    /// The server intake already checked ownership, rate, sequence and
    /// magnitude; this writes the same runtime state `Humanoid:Move` and a
    /// `Jump` request write produce, and stores the requested facing yaw.
    pub(crate) fn apply_network_intent(
        &mut self,
        humanoid: Ref,
        movement: Vector3,
        jump: bool,
        camera_relative: bool,
        root_yaw: Option<f32>,
    ) {
        if self.dom.instance(humanoid).is_none() {
            return;
        }
        if let Ok(mut signals) = CharacterService::humanoid_move(self, humanoid, movement, false) {
            self.pending_signals.append(&mut signals);
        }
        let _ = self.humanoid_request_jump(humanoid, jump);
        if let Some(instance) = self.dom.instance(humanoid) {
            self.set_enum(
                &instance,
                "RotationType",
                if camera_relative { 1 } else { 0 },
            );
        }
        let runtime = self.runtime_entry(humanoid);
        runtime.forced_yaw = if camera_relative { root_yaw } else { None };
    }

    /// Emits the current intent snapshot to the installed sink, if any.
    fn emit_intent(&mut self) {
        if self.kind != ScriptContextKind::Client {
            return;
        }
        self.intent_sequence = self.intent_sequence.saturating_add(1);
        let intent = MovementIntent {
            sequence: self.intent_sequence,
            movement: self.intent_movement,
            jump: self.intent_jump,
            camera_relative: self.intent_camera_relative,
            root_yaw: self.intent_root_yaw,
        };
        if let Some(sink) = self.intent_sink.as_mut() {
            sink(intent);
        }
    }

    /// The simulated time the controller has advanced.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// Resolves each client player's `Character` reference from the replica.
    ///
    /// `Player.Character` is not replicated as an ordinary property. The
    /// server replicates the character model under `Workspace`; the client
    /// matches it to the player by name and assigns the local reference, then
    /// raises the normal `CharacterAdded` sequence. The same step records each
    /// replica's authoritative `NetworkHumanoidState` and root velocity for
    /// the procedural animator.
    pub fn resolve_client_characters(&mut self, output: &mut PhysicsStepOutput, sim_delta: f64) {
        let mut signals = Vec::new();
        self.sync_replicated_humanoids(sim_delta, &mut signals);
        let (Some(players), Some(workspace)) = (self.players_service(), self.workspace()) else {
            output.signals.extend(signals);
            return;
        };
        let models: Vec<Instance> = workspace
            .children()
            .into_iter()
            .filter(|child| child.is_a("Model"))
            .filter(|child| character::find_humanoid(child).is_some())
            .collect();
        for player in players.children() {
            if !player.is_a("Player") {
                continue;
            }
            let referent = player.referent();
            let current = match player.get_property("Character") {
                Some(Variant::Ref(referent)) => referent,
                _ => None,
            };
            if let Some(current) = current
                && self
                    .dom
                    .instance(current)
                    .is_some_and(|instance| instance.parent().is_some())
            {
                continue;
            }
            let Some(model) = models
                .iter()
                .find(|model| model.name() == player.name())
                .cloned()
            else {
                continue;
            };
            self.dom.without_event_observer(|| {
                let _ = player.load_property("Character", Variant::Ref(Some(model.referent())));
            });
            if let Some(humanoid) = character::find_humanoid(&model)
                && !matches!(
                    humanoid.get_property("RootPart"),
                    Some(Variant::Ref(Some(_)))
                )
                && let Some(root) = character::find_root(&model)
            {
                self.dom.without_event_observer(|| {
                    let _ = humanoid.load_property("RootPart", Variant::Ref(Some(root.referent())));
                });
            }
            signals.push(state_signal(
                referent,
                "CharacterAdded",
                vec![EventArg::Instance(Some(model.referent()))],
            ));
            signals.push(changed_signal(referent, "Character"));
        }
        output.signals.extend(signals);
    }

    /// Records the authoritative state and root motion of replicated
    /// Humanoids on a client.
    ///
    /// The server publishes `Humanoid.NetworkHumanoidState` on every state
    /// transition; a client has no state machine of its own, so this is the
    /// only source for remote characters. Root motion is measured from the
    /// replicated `CFrame` so the procedural animator can pick an idle or walk
    /// pose with the same state.
    fn sync_replicated_humanoids(&mut self, sim_delta: f64, signals: &mut Vec<SignalEmission>) {
        if self.kind != ScriptContextKind::Client {
            return;
        }
        let Some(workspace) = self.workspace() else {
            self.replicated.clear();
            return;
        };
        let physics = Rc::clone(&self.physics);
        let delta = sim_delta as f32;
        let mut alive = HashSet::new();
        for descendant in workspace.descendants() {
            if !descendant.is_a("Humanoid") {
                continue;
            }
            let referent = descendant.referent();
            let state = match descendant.get_property_for_load("NetworkHumanoidState") {
                Some(Variant::Enum(value)) => Some(value.0),
                _ => None,
            };
            let Some(state) = state else {
                self.replicated.remove(&referent);
                continue;
            };
            alive.insert(referent);
            let root = descendant
                .parent()
                .filter(|model| model.is_a("Model"))
                .and_then(|model| character::find_root(&model));
            let root_position = root
                .as_ref()
                .and_then(|root| match root.get_property("CFrame") {
                    Some(Variant::CFrame(cframe)) => Some(cframe.position()),
                    _ => None,
                });
            let known = self
                .replicated
                .entry(referent)
                .or_insert(ReplicatedHumanoid {
                    state,
                    reported_state: state,
                    reported_running: 0.0,
                    reported_swimming: 0.0,
                    reported_climbing: 0.0,
                    last_root: None,
                    velocity: Vector3::ZERO,
                });
            let previous_state = known.state;
            known.state = state;
            if let (Some(previous), Some(current), true) =
                (known.last_root, root_position, delta > 0.0)
            {
                let difference = current - previous;
                known.velocity = Vector3::new(difference.x, 0.0, difference.z) * (1.0 / delta);
                // The client receives poses, not the server's physics state.
                // Scripts such as the default character sounds read
                // `AssemblyLinearVelocity`, so derive it from the replicated
                // root motion, including the vertical component a landing
                // sound needs. This is the velocity the real client observes.
                if let Some(root) = &root {
                    let velocity = difference * (1.0 / delta);
                    let _ =
                        root.load_property("AssemblyLinearVelocity", Variant::Vector3(velocity));
                    // The script-facing velocity is read from the physics
                    // mirror, so update the world in the same frame.
                    if let Ok(mut physics) = physics.try_borrow_mut() {
                        physics.set_assembly_linear_velocity(root.referent(), velocity);
                    }
                }
            }
            known.last_root = root_position;
            if state != previous_state {
                // The client receives the state transition but not the
                // server's named state event, so it re-emits the documented
                // general and per-state signals for scripts such as the
                // default character sounds and Animate.
                signals.push(state_signal(
                    referent,
                    "StateChanged",
                    vec![state_arg(previous_state), state_arg(state)],
                ));
            }
            if state != previous_state || known.reported_state != state {
                known.reported_state = state;
                let event = match state {
                    state::JUMPING => Some("Jumping"),
                    state::FREEFALL => Some("FreeFalling"),
                    state::GETTING_UP => Some("GettingUp"),
                    state::FALLING_DOWN => Some("FallingDown"),
                    state::SEATED => Some("Seated"),
                    state::PLATFORM_STANDING => Some("PlatformStanding"),
                    state::DEAD => Some("Died"),
                    _ => None,
                };
                if let Some(event) = event {
                    signals.push(state_signal(referent, event, Vec::new()));
                }
            }
            let walk_speed = Self::float_property(&descendant, "WalkSpeed", 16.0).max(0.0);
            let running = if matches!(state, state::RUNNING | state::LANDED) {
                known.velocity.magnitude()
            } else {
                0.0
            };
            if (running - known.reported_running).abs() >= 0.01 {
                known.reported_running = running;
                signals.push(state_signal(
                    referent,
                    "Running",
                    vec![EventArg::Value(Variant::Float32(running))],
                ));
            }
            let swimming = if state == state::SWIMMING {
                walk_speed * self.config.swim_speed_factor
            } else {
                0.0
            };
            if (swimming - known.reported_swimming).abs() >= 0.01 {
                known.reported_swimming = swimming;
                signals.push(state_signal(
                    referent,
                    "Swimming",
                    vec![EventArg::Value(Variant::Float32(swimming))],
                ));
            }
            let climbing = if state == state::CLIMBING {
                walk_speed * self.config.climb_speed_factor
            } else {
                0.0
            };
            if (climbing - known.reported_climbing).abs() >= 0.01 {
                known.reported_climbing = climbing;
                signals.push(state_signal(
                    referent,
                    "Climbing",
                    vec![EventArg::Value(Variant::Float32(climbing))],
                ));
            }
        }
        self.replicated
            .retain(|referent, _| alive.contains(referent));
    }

    /// Takes the frame's deferred character work.
    ///
    /// The host applies these actions after its script scheduler has drained
    /// the frame and after dropping this system's borrow: a character is
    /// attached to `Workspace` only after the `CharacterAdded` handlers have
    /// seen it unparented, and death-joint destruction happens after `Died`
    /// handlers have run so the event precedes the destruction signals.
    pub fn take_finish_actions(&mut self) -> FinishActions {
        FinishActions {
            parents: std::mem::take(&mut self.pending_parents),
            character_links: std::mem::take(&mut self.pending_character_links),
            breaks: std::mem::take(&mut self.pending_breaks),
        }
    }

    /// Re-asserts a player's character link after the host parents it.
    pub fn reassert_character_link(&self, player: Ref, character: Ref) {
        if let Some(player) = self.dom.instance(player) {
            self.dom.without_event_observer(|| {
                let _ = player.load_property("Character", Variant::Ref(Some(character)));
            });
        }
    }

    /// The tree instance for a referent, for the host's finish pass.
    pub fn instance(&self, referent: Ref) -> Option<Instance> {
        self.dom.instance(referent)
    }

    /// The workspace used by the host's finish pass.
    pub fn workspace_for_finish(&self) -> Option<Instance> {
        character::workspace(&self.dom)
    }

    /// Builds the default character rig at its rest pose.
    ///
    /// The model is detached; a caller parents it through the host's
    /// [`CharacterSystem::take_finish_actions`] pass.
    pub fn build_default_character(&self, name: &str) -> Result<Instance, CharacterError> {
        character::build_default_character(&self.dom, name)
    }

    fn now(&self) -> f64 {
        self.time
    }

    fn workspace(&self) -> Option<Instance> {
        character::workspace(&self.dom)
    }

    fn players_service(&self) -> Option<Instance> {
        self.dom.root().find_service("Players").ok().flatten()
    }

    fn gravity(&self) -> f32 {
        self.workspace()
            .and_then(|workspace| match workspace.get_property("Gravity") {
                Some(Variant::Float32(value)) => Some(value),
                Some(Variant::Float64(value)) => Some(value as f32),
                _ => None,
            })
            .unwrap_or(self.config.gravity)
    }

    fn float_property(instance: &Instance, property: &str, fallback: f32) -> f32 {
        match instance.get_property(property) {
            Some(Variant::Float32(value)) => value,
            Some(Variant::Float64(value)) => value as f32,
            Some(Variant::Int32(value)) => value as f32,
            Some(Variant::Int64(value)) => value as f32,
            _ => fallback,
        }
    }

    fn bool_property(instance: &Instance, property: &str, fallback: bool) -> bool {
        match instance.get_property(property) {
            Some(Variant::Bool(value)) => value,
            _ => fallback,
        }
    }

    fn vector_property(instance: &Instance, property: &str, fallback: Vector3) -> Vector3 {
        match instance.get_property(property) {
            Some(Variant::Vector3(value)) => value,
            _ => fallback,
        }
    }

    fn enum_property(instance: &Instance, property: &str, fallback: u32) -> u32 {
        match instance.get_property(property) {
            Some(Variant::Enum(value)) => value.0,
            Some(Variant::Int32(value)) if value >= 0 => value as u32,
            _ => fallback,
        }
    }

    /// Reads an engine-owned enum property through the host raw path.
    ///
    /// `Humanoid.RotationType` and `Humanoid.NetworkHumanoidState` are tagged
    /// `NotScriptable`, so the script-facing read returns `None`; the host
    /// still needs their stored values.
    fn enum_property_raw(instance: &Instance, property: &str, fallback: u32) -> u32 {
        match instance.get_property_for_load(property) {
            Some(Variant::Enum(value)) => value.0,
            Some(Variant::Int32(value)) if value >= 0 => value as u32,
            _ => fallback,
        }
    }

    /// Publishes the runtime state into the replicated hidden property.
    fn publish_network_state(&self, humanoid: Ref, value: u32) {
        if self.kind != ScriptContextKind::Server {
            return;
        }
        let Some(instance) = self.dom.instance(humanoid) else {
            return;
        };
        if Self::enum_property_raw(&instance, "NetworkHumanoidState", u32::MAX) != value {
            self.quiet_set(
                &instance,
                "NetworkHumanoidState",
                Variant::Enum(EnumValue(value)),
            );
        }
    }

    fn set_vector(&self, instance: &Instance, property: &str, value: Vector3) {
        if Self::vector_property(instance, property, Vector3::new(f32::NAN, 0.0, 0.0)) != value {
            self.quiet_set(instance, property, Variant::Vector3(value));
        }
    }

    fn set_ref(&self, instance: &Instance, property: &str, value: Option<Ref>) {
        let current = match instance.get_property(property) {
            Some(Variant::Ref(current)) => current,
            _ => None,
        };
        if current != value {
            self.quiet_set(instance, property, Variant::Ref(value));
        }
    }

    fn set_bool(&self, instance: &Instance, property: &str, value: bool) {
        if Self::bool_property(instance, property, !value) != value {
            self.quiet_set(instance, property, Variant::Bool(value));
        }
    }

    fn set_enum(&self, instance: &Instance, property: &str, value: u32) {
        let current = match instance.get_property(property) {
            Some(Variant::Enum(current)) => Some(current.0),
            _ => None,
        };
        if current != Some(value) {
            self.quiet_set(instance, property, Variant::Enum(EnumValue(value)));
        }
    }

    /// Writes a controller-owned property without dispatching DOM signals.
    ///
    /// The controller runs while the host holds its borrow; a `Changed` or
    /// `ChildAdded` handler that called a Humanoid method would then re-enter
    /// the service. Occurrences stay queued for replication, and every
    /// script-facing signal the spec requires is emitted through
    /// `SignalEmission` instead.
    fn quiet_set(&self, instance: &Instance, property: &str, value: Variant) {
        let _ = self
            .dom
            .without_event_observer(|| instance.load_property(property, value));
    }

    /// Ensures a runtime exists for a Humanoid reference.
    fn runtime_entry(&mut self, humanoid: Ref) -> &mut HumanoidRuntime {
        self.humans.entry(humanoid).or_default()
    }

    /// Refreshes the cache fields that depend on the tree.
    fn refresh_runtime(&mut self, humanoid: &Instance, runtime: &mut HumanoidRuntime) {
        let model = humanoid.parent();
        let model_ref = model.as_ref().map(Instance::referent);
        runtime.model = model_ref;
        let root = model.as_ref().and_then(character::find_root);
        runtime.root = root.as_ref().map(Instance::referent);
        runtime.part_id = runtime
            .root
            .and_then(|root| self.physics.borrow().part_id(root));
        if let Some(model) = &model {
            let rig_type = Self::enum_property(humanoid, "RigType", 0);
            let primary = if rig_type == 1 {
                runtime.root.and_then(|root| self.dom.instance(root))
            } else {
                character::find_part(model, "Head")
            };
            let current = match model.get_property("PrimaryPart") {
                Some(Variant::Ref(current)) => current,
                _ => None,
            };
            let wanted = primary.as_ref().map(Instance::referent);
            if current != wanted {
                let _ = model.set_property("PrimaryPart", Variant::Ref(wanted));
            }
        }
        if runtime.part_id.is_none() {
            runtime.grounded = false;
        }
    }

    /// The root centre height for one Humanoid and its root.
    /// The water sensor of `docs/spec/terrain.md` 3.8.4.
    ///
    /// The Head centre is the sensor; a character without a Head uses its
    /// root centre. Without an installed terrain, water never exists.
    fn in_water(&self, root: &Instance, root_position: Vector3) -> bool {
        let Some(terrain) = &self.terrain else {
            return false;
        };
        let point = root
            .parent()
            .and_then(|model| character::find_part(&model, "Head"))
            .and_then(|head| self.physics.borrow().part_cframe(head.referent()))
            .map_or(root_position, |cframe| cframe.position());
        terrain.borrow_mut().water_at(point)
    }

    fn root_height(&self, humanoid: &Instance, root: &Instance) -> f32 {
        let rig_type = Self::enum_property(humanoid, "RigType", 0);
        let root_size_y = match root.get_property("Size") {
            Some(Variant::Vector3(size)) => size.y,
            _ => 2.0,
        };
        let hip_height = Self::float_property(humanoid, "HipHeight", 0.0);
        let leg_length = if rig_type == 1 {
            0.0
        } else {
            humanoid
                .parent()
                .and_then(|model| character::find_part(&model, "Left Leg"))
                .and_then(|leg| match leg.get_property("Size") {
                    Some(Variant::Vector3(size)) => Some(size.y),
                    _ => None,
                })
                .unwrap_or(2.0)
        };
        character::root_height(rig_type, root_size_y, hip_height, leg_length)
    }

    fn max_slope(&self, humanoid: &Instance) -> f32 {
        Self::float_property(humanoid, "MaxSlopeAngle", 89.0).clamp(0.0, 89.0)
    }

    fn probe_floor(
        &self,
        origin: Vector3,
        footprint: Vector3,
        length: f32,
        exclude: Ref,
    ) -> FloorProbe {
        if !(length.is_finite() && length > 0.0) {
            return FloorProbe::Miss;
        }
        let filter = QueryFilter {
            exclude: vec![exclude],
            ..QueryFilter::default()
        };
        // Four downward rays at the corners of the root footprint. A central
        // ray alone misses a step whose edge lies under the footprint; exact
        // shape casts are not needed for the spec's flat-floor vectors.
        let half_x = (footprint.x * 0.5).max(0.02) * 0.98;
        let half_z = (footprint.z * 0.5).max(0.02) * 0.98;
        let offsets = [
            Vector3::new(-half_x, 0.0, -half_z),
            Vector3::new(half_x, 0.0, -half_z),
            Vector3::new(-half_x, 0.0, half_z),
            Vector3::new(half_x, 0.0, half_z),
        ];
        let mut best: Option<(f32, WorldRaycastResult)> = None;
        for offset in offsets {
            let ray_origin = origin + offset;
            let result = self.physics.borrow().raycast_current(
                ray_origin,
                Vector3::new(0.0, -length, 0.0),
                &filter,
            );
            let Ok(Some(hit)) = result else {
                continue;
            };
            if best.is_none_or(|(distance, _)| hit.distance < distance) {
                best = Some((hit.distance, hit));
            }
        }
        let Some((_, hit)) = best else {
            return FloorProbe::Miss;
        };
        FloorProbe::Hit {
            part: hit.instance,
            top: hit.position.y,
            normal_y: hit.normal.y,
            material: hit.material,
            position: hit.position,
        }
    }

    fn is_walkable(normal_y: f32, max_slope: f32) -> bool {
        normal_y >= max_slope.to_radians().cos()
    }

    fn floor_result(probe: FloorProbe, max_slope: f32) -> Option<(Ref, f32, u32, Vector3)> {
        match probe {
            FloorProbe::Hit {
                part,
                top,
                normal_y,
                material,
                position,
            } if Self::is_walkable(normal_y, max_slope) => Some((part, top, material, position)),
            _ => None,
        }
    }

    fn raycast_hit_floor(probe: FloorProbe, max_slope: f32) -> bool {
        matches!(
            probe,
            FloorProbe::Hit { normal_y, .. } if Self::is_walkable(normal_y, max_slope)
        )
    }

    /// The state-dependent speed factor and movement eligibility.
    fn effective_speed(&self, humanoid: &Instance, runtime: &HumanoidRuntime) -> f32 {
        let walk_speed = Self::float_property(humanoid, "WalkSpeed", 16.0).max(0.0);
        let magnitude = runtime.move_magnitude.clamp(0.0, 1.0);
        match runtime.state {
            state::RUNNING | state::LANDED | state::JUMPING | state::FREEFALL => {
                walk_speed * magnitude
            }
            state::SWIMMING => walk_speed * self.config.swim_speed_factor * magnitude,
            state::CLIMBING => walk_speed * self.config.climb_speed_factor,
            _ => 0.0,
        }
    }

    fn enter_state(
        &self,
        humanoid: Ref,
        runtime: &mut HumanoidRuntime,
        new_state: u32,
        seated: Option<Ref>,
        signals: &mut Vec<SignalEmission>,
    ) {
        let old = runtime.state;
        if old == new_state {
            return;
        }
        runtime.state = new_state;
        runtime.state_started = self.now();
        self.publish_network_state(humanoid, new_state);
        signals.push(state_signal(
            humanoid,
            "StateChanged",
            vec![state_arg(old), state_arg(new_state)],
        ));
        if let Some(arg) = dedicated_exit_arg(old) {
            signals.push(state_signal(humanoid, state_event_name(old), vec![arg]));
        }
        if let Some(arg) = dedicated_state_arg(new_state, seated) {
            signals.push(state_signal(
                humanoid,
                state_event_name(new_state),
                vec![arg],
            ));
        }
    }

    /// Registers every Humanoid under the workspace and validates its rig.
    fn refresh_humanoids(&mut self, signals: &mut Vec<SignalEmission>) {
        let Some(workspace) = self.workspace() else {
            self.humans.clear();
            return;
        };
        let mut alive = HashSet::new();
        for descendant in workspace.descendants() {
            if !descendant.is_a("Humanoid") {
                continue;
            }
            let referent = descendant.referent();
            let Some(model) = descendant.parent() else {
                continue;
            };
            if !model.is_a("Model") {
                continue;
            }
            alive.insert(referent);
            let new_runtime = !self.humans.contains_key(&referent);
            let mut runtime = self.humans.remove(&referent).unwrap_or_default();
            self.refresh_runtime(&descendant, &mut runtime);
            if new_runtime {
                runtime.state = self.initial_state(&descendant, &runtime);
            }
            let invalid = self.rig_invalid(&descendant, &model, &runtime);
            let root = runtime.root;
            let state_now = runtime.state;
            self.humans.insert(referent, runtime);
            self.publish_network_state(referent, state_now);
            self.set_ref(&descendant, "RootPart", root);
            if invalid {
                self.die(referent, signals);
            }
        }
        self.humans.retain(|referent, _| {
            alive.contains(referent)
                || self
                    .dom
                    .instance(*referent)
                    .is_some_and(|instance| instance.is_a("Humanoid"))
        });
    }

    fn initial_state(&self, humanoid: &Instance, runtime: &HumanoidRuntime) -> u32 {
        let Some(root_ref) = runtime.root else {
            return state::RUNNING;
        };
        let Some(root) = self.dom.instance(root_ref) else {
            return state::RUNNING;
        };
        let Some(model) = runtime
            .model
            .and_then(|referent| self.dom.instance(referent))
        else {
            return state::RUNNING;
        };
        let Some(Variant::CFrame(cframe)) = root.get_property("CFrame") else {
            return state::RUNNING;
        };
        let height = self.root_height(humanoid, &root);
        let footprint = match root.get_property("Size") {
            Some(Variant::Vector3(size)) => size,
            _ => Vector3::new(2.0, 2.0, 1.0),
        };
        let probe = self.probe_floor(
            cframe.position(),
            footprint,
            height + 0.01,
            model.referent(),
        );
        if Self::raycast_hit_floor(probe, self.max_slope(humanoid)) {
            state::RUNNING
        } else {
            state::FREEFALL
        }
    }

    /// Whether the rig is missing the topology its `RigType` requires.
    fn rig_invalid(
        &self,
        humanoid: &Instance,
        model: &Instance,
        runtime: &HumanoidRuntime,
    ) -> bool {
        if runtime.dead {
            return false;
        }
        let rig_type = Self::enum_property(humanoid, "RigType", 0);
        let requires_neck = Self::bool_property(humanoid, "RequiresNeck", true);
        if rig_type == 1 {
            let upper = character::find_part(model, "UpperTorso");
            let lower = character::find_part(model, "LowerTorso");
            if upper.is_none() || lower.is_none() {
                return true;
            }
            if requires_neck {
                let Some(head) = character::find_part(model, "Head") else {
                    return true;
                };
                let Some(upper) = upper else {
                    return true;
                };
                if !joint_connects(model, "Neck", &upper, &head) {
                    return true;
                }
            }
            false
        } else {
            let Some(torso) = character::find_part(model, "Torso") else {
                return true;
            };
            if requires_neck {
                let Some(head) = character::find_part(model, "Head") else {
                    return true;
                };
                if !joint_connects(model, "Neck", &torso, &head) {
                    return true;
                }
            }
            false
        }
    }

    fn health(&self, humanoid: &Instance) -> f32 {
        Self::float_property(humanoid, "Health", 100.0).max(0.0)
    }

    fn max_health(&self, humanoid: &Instance) -> f32 {
        Self::float_property(humanoid, "MaxHealth", 100.0).max(0.0)
    }

    /// Runs the death sequence for one Humanoid.
    fn die(&mut self, humanoid: Ref, signals: &mut Vec<SignalEmission>) {
        let Some(instance) = self.dom.instance(humanoid) else {
            return;
        };
        let mut runtime = self.humans.remove(&humanoid).unwrap_or_default();
        if runtime.model.is_none() {
            self.refresh_runtime(&instance, &mut runtime);
        }
        if runtime.dead {
            self.humans.insert(humanoid, runtime);
            return;
        }
        runtime.dead = true;
        let current = self.health(&instance);
        if current.abs() > 1.0e-6 {
            self.quiet_set(&instance, "Health", Variant::Float32(0.0));
            signals.push(state_signal(
                humanoid,
                "HealthChanged",
                vec![EventArg::Value(Variant::Float32(0.0))],
            ));
        }
        let dead_enabled = runtime.enabled[state::DEAD as usize];
        let old_state = runtime.state;
        if dead_enabled {
            self.enter_state(humanoid, &mut runtime, state::DEAD, None, signals);
        }
        let became_dead = dead_enabled && old_state != state::DEAD;
        let in_workspace = self
            .workspace()
            .is_some_and(|workspace| instance.is_descendant_of(&workspace));
        if became_dead && in_workspace {
            signals.push(state_signal(humanoid, "Died", Vec::new()));
        }
        if Self::bool_property(&instance, "BreakJointsOnDeath", true)
            && let Some(model) = runtime.model.and_then(|model| self.dom.instance(model))
        {
            for descendant in model.descendants() {
                if is_breakable_joint(&descendant) {
                    self.pending_breaks.push(descendant.referent());
                }
            }
        }
        if runtime.move_to.take().is_some() {
            signals.push(state_signal(
                humanoid,
                "MoveToFinished",
                vec![EventArg::Value(Variant::Bool(false))],
            ));
        }
        runtime.move_direction = Vector3::ZERO;
        runtime.move_magnitude = 0.0;
        self.set_vector(&instance, "MoveDirection", Vector3::ZERO);
        self.schedule_respawn(&instance);
        self.humans.insert(humanoid, runtime);
    }

    fn schedule_respawn(&mut self, instance: &Instance) {
        if self.kind != ScriptContextKind::Server {
            return;
        }
        let Some(model) = instance.parent() else {
            return;
        };
        let Some(players) = self.players_service() else {
            return;
        };
        for player in players.children() {
            if !player.is_a("Player") {
                continue;
            }
            let character = match player.get_property("Character") {
                Some(Variant::Ref(referent)) => referent,
                _ => None,
            };
            if character != Some(model.referent()) {
                continue;
            }
            let respawn_time = Self::float_property(&players, "RespawnTime", 5.0).max(0.0) as f64;
            let due = self.now() + respawn_time;
            self.respawns.insert(player.referent(), due);
            break;
        }
    }

    fn forcefield_protected(&self, instance: &Instance) -> bool {
        if let Some(model) = instance.parent() {
            if has_forcefield(&model) {
                return true;
            }
            if character::find_root(&model).is_some_and(|root| has_forcefield(&root)) {
                return true;
            }
        }
        let mut seen = HashSet::new();
        let mut current = Some(instance.clone());
        while let Some(node) = current {
            let class = node.class_name();
            if class == "Workspace" || class == "DataModel" {
                break;
            }
            if seen.insert(node.referent()) && has_forcefield(&node) {
                return true;
            }
            if let Some(parent) = node.parent() {
                if parent.class_name() == "Workspace" {
                    break;
                }
                current = Some(parent);
            } else {
                break;
            }
        }
        false
    }

    /// Cancels an active `MoveTo` with `MoveToFinished(false)`.
    fn cancel_move_to(
        &self,
        runtime: &mut HumanoidRuntime,
        signals: &mut Vec<SignalEmission>,
        humanoid: Ref,
    ) {
        if runtime.move_to.take().is_some() {
            signals.push(state_signal(
                humanoid,
                "MoveToFinished",
                vec![EventArg::Value(Variant::Bool(false))],
            ));
        }
    }

    /// The camera yaw, when a current camera exists.
    fn camera_yaw(&self) -> Option<f32> {
        let camera = self
            .workspace()?
            .get_property("CurrentCamera")
            .and_then(|value| match value {
                Variant::Ref(referent) => referent,
                _ => None,
            })
            .and_then(|referent| self.dom.instance(referent))?;
        let cframe = match camera.get_property("CFrame") {
            Some(Variant::CFrame(cframe)) => cframe,
            _ => return None,
        };
        let look = cframe.look_vector();
        Some((-look.x).atan2(-look.z))
    }

    fn camera_cframe(&self) -> Option<CFrame> {
        let camera = self
            .workspace()?
            .get_property("CurrentCamera")
            .and_then(|value| match value {
                Variant::Ref(referent) => referent,
                _ => None,
            })
            .and_then(|referent| self.dom.instance(referent))?;
        match camera.get_property("CFrame") {
            Some(Variant::CFrame(cframe)) => Some(cframe),
            _ => None,
        }
    }

    fn yaw_of(cframe: CFrame) -> f32 {
        let look = cframe.look_vector();
        (-look.x).atan2(-look.z)
    }
}

fn state_arg(value: u32) -> EventArg {
    EventArg::Enum {
        enumeration: "HumanoidStateType".to_owned(),
        value,
    }
}

fn state_signal(humanoid: Ref, name: &str, args: Vec<EventArg>) -> SignalEmission {
    SignalEmission {
        instance: humanoid,
        target: SignalTarget::Named(name.to_owned()),
        args,
    }
}

fn changed_signal(instance: Ref, property: &str) -> SignalEmission {
    SignalEmission {
        instance,
        target: SignalTarget::Changed {
            property: property.to_owned(),
        },
        args: Vec::new(),
    }
}

fn dedicated_state_event(value: u32) -> Option<&'static str> {
    match value {
        state::JUMPING => Some("Jumping"),
        state::FREEFALL => Some("FreeFalling"),
        state::FALLING_DOWN => Some("FallingDown"),
        state::GETTING_UP => Some("GettingUp"),
        state::RAGDOLL => Some("Ragdoll"),
        state::SEATED => Some("Seated"),
        state::PLATFORM_STANDING => Some("PlatformStanding"),
        _ => None,
    }
}

fn state_event_name(value: u32) -> &'static str {
    dedicated_state_event(value).unwrap_or("StateChanged")
}

fn dedicated_state_arg(value: u32, seated: Option<Ref>) -> Option<EventArg> {
    match value {
        state::SEATED => Some(EventArg::Instance(seated)),
        state::JUMPING
        | state::FREEFALL
        | state::FALLING_DOWN
        | state::GETTING_UP
        | state::RAGDOLL
        | state::PLATFORM_STANDING => Some(EventArg::Value(Variant::Bool(true))),
        _ => None,
    }
}

fn dedicated_exit_arg(value: u32) -> Option<EventArg> {
    match value {
        state::SEATED => Some(EventArg::Instance(None)),
        state::JUMPING
        | state::FREEFALL
        | state::FALLING_DOWN
        | state::GETTING_UP
        | state::RAGDOLL
        | state::PLATFORM_STANDING => Some(EventArg::Value(Variant::Bool(false))),
        _ => None,
    }
}

fn is_breakable_joint(instance: &Instance) -> bool {
    let class = instance.class_name();
    instance.is_a("JointInstance")
        || matches!(
            class,
            "WeldConstraint"
                | "Snap"
                | "Glue"
                | "Weld"
                | "Motor"
                | "Motor6D"
                | "HingeConstraint"
                | "BallSocketConstraint"
                | "AnimationConstraint"
        )
        || instance.is_a("Constraint")
}

fn has_forcefield(instance: &Instance) -> bool {
    instance
        .children()
        .iter()
        .any(|child| child.class_name() == "ForceField")
}

fn joint_connects(model: &Instance, name: &str, part0: &Instance, part1: &Instance) -> bool {
    model.descendants().into_iter().any(|descendant| {
        if descendant.name() != name || !descendant.is_a("Motor6D") {
            return false;
        }
        let first = match descendant.get_property("Part0") {
            Some(Variant::Ref(referent)) => referent,
            _ => None,
        };
        let second = match descendant.get_property("Part1") {
            Some(Variant::Ref(referent)) => referent,
            _ => None,
        };
        first == Some(part0.referent()) && second == Some(part1.referent())
    })
}

impl PhysicsStep for CharacterSystem {
    fn step(&mut self, sim_delta: f64, output: &mut PhysicsStepOutput) {
        if self.kind != ScriptContextKind::Server {
            self.physics.borrow_mut().step(sim_delta, output);
            return;
        }
        if sim_delta.is_finite() && sim_delta > 0.0 {
            let now = self.now();
            let mut early = Vec::new();
            self.learn_players(&mut early);
            self.process_respawns(now, &mut early);
            self.process_forcefields(now);

            self.physics.borrow_mut().sync_tree();
            self.refresh_humanoids(&mut early);
            self.pre_step(sim_delta, &mut early);

            // The physics provider clears the output itself; lifecycle and
            // pre-step signals are appended after it so they survive.
            self.physics.borrow_mut().step(sim_delta, output);
            self.time += sim_delta;
            let mut signals = Vec::new();
            self.post_step(sim_delta, &mut signals);
            self.physics.borrow_mut().flush_writes(output);
            output.signals.extend(early);
            output.signals.extend(signals);
            output
                .signals
                .extend(std::mem::take(&mut self.pending_signals));
            self.finish_touches(output);
        } else {
            self.physics.borrow_mut().step(sim_delta, output);
        }
    }
}

impl CharacterSystem {
    fn pre_step(&mut self, sim_delta: f64, signals: &mut Vec<SignalEmission>) {
        let mut humanoids: Vec<Ref> = self.humans.keys().copied().collect();
        humanoids.sort_unstable();
        for humanoid in humanoids {
            let Some(instance) = self.dom.instance(humanoid) else {
                continue;
            };
            let mut runtime = match self.humans.remove(&humanoid) {
                Some(runtime) => runtime,
                None => continue,
            };
            self.pre_step_one(&instance, &mut runtime, sim_delta, signals);
            self.humans.insert(humanoid, runtime);
        }
    }

    fn pre_step_one(
        &mut self,
        humanoid: &Instance,
        runtime: &mut HumanoidRuntime,
        sim_delta: f64,
        signals: &mut Vec<SignalEmission>,
    ) {
        if runtime.dead {
            return;
        }
        let referent = humanoid.referent();
        let state_before = runtime.state;
        if self.health(humanoid) <= 0.0 {
            self.die(referent, signals);
            return;
        }
        let evaluate = Self::bool_property(humanoid, "EvaluateStateMachine", true);

        // Consume the one-shot jump request.
        let jump_requested = Self::bool_property(humanoid, "Jump", false);
        if jump_requested {
            self.set_bool(humanoid, "Jump", false);
        }
        if jump_requested && evaluate {
            let jump_enabled = runtime.enabled[state::JUMPING as usize];
            let allowed_state = matches!(
                runtime.state,
                state::RUNNING | state::LANDED | state::SEATED | state::CLIMBING | state::SWIMMING
            );
            let ground_ok = runtime.grounded
                || matches!(
                    runtime.state,
                    state::SEATED | state::CLIMBING | state::SWIMMING
                );
            let blocked = matches!(
                runtime.state,
                state::DEAD | state::PHYSICS | state::FLYING | state::PLATFORM_STANDING
            );
            let use_power = Self::bool_property(humanoid, "UseJumpPower", true);
            let jump_power = Self::float_property(humanoid, "JumpPower", 50.0).clamp(0.0, 1000.0);
            let jump_height = Self::float_property(humanoid, "JumpHeight", 7.2).clamp(0.0, 1000.0);
            let gravity = self.gravity();
            let takeoff = if use_power {
                jump_power
            } else if gravity > 0.0 {
                (2.0 * gravity * jump_height).sqrt()
            } else {
                0.0
            };
            if jump_enabled && allowed_state && ground_ok && !blocked && takeoff > 0.0 {
                runtime.grounded = false;
                self.set_bool(humanoid, "Sit", false);
                self.set_ref(humanoid, "SeatPart", None);
                self.enter_state(referent, runtime, state::JUMPING, None, signals);
                self.velocity_target(humanoid, runtime, takeoff);
                self.set_vector(humanoid, "MoveDirection", runtime.move_direction);
                runtime.force_speed_report = true;
                return;
            }
        }

        // Movement intent: an active MoveTo steers toward its goal.
        let root_position = runtime
            .part_id
            .and_then(|id| {
                self.physics
                    .borrow()
                    .world()
                    .part(id)
                    .map(|part| part.cframe().position())
            })
            .unwrap_or(Vector3::ZERO);
        let mut direction = runtime.move_direction;
        let mut magnitude = runtime.move_magnitude;
        if let Some(move_to) = runtime.move_to.clone() {
            let goal = match move_to.part {
                Some(part_ref) => self
                    .dom
                    .instance(part_ref)
                    .and_then(|part| match part.get_property("CFrame") {
                        Some(Variant::CFrame(cframe)) => {
                            Some((cframe * CFrame::from_position(move_to.object_point)).position())
                        }
                        _ => None,
                    })
                    .unwrap_or(move_to.goal),
                None => move_to.goal,
            };
            let mut delta = goal - root_position;
            delta.y = 0.0;
            if delta.magnitude() > 1.0e-6 {
                direction = delta.unit();
                magnitude = 1.0;
            } else {
                direction = Vector3::ZERO;
                magnitude = 0.0;
            }
        }
        if evaluate {
            if state_before == state::SEATED || state_before == state::PLATFORM_STANDING {
                direction = Vector3::ZERO;
                magnitude = 0.0;
            }
            // `Humanoid:Move(direction, true)` resolves the camera yaw at the
            // call, and the native controller passes a world direction, so the
            // direction is never rotated here. The rotation type only selects
            // the facing target: a networked intent carries its own root yaw,
            // and an offline host reads the value the controller stored.
            let facing_yaw = runtime.forced_yaw.or_else(|| {
                (Self::enum_property_raw(humanoid, "RotationType", 0) == 1)
                    .then(|| self.camera_yaw())
                    .flatten()
            });
            // Auto-rotate toward the requested facing, or the movement
            // direction when nothing camera-relative is active.
            if Self::bool_property(humanoid, "AutoRotate", true)
                && matches!(
                    runtime.state,
                    state::RUNNING | state::LANDED | state::SWIMMING | state::CLIMBING
                )
                && (direction.magnitude() > 1.0e-6 || facing_yaw.is_some())
                && let Some(root) = runtime.root
                && let Some(root_part) = self.dom.instance(root)
            {
                let current = self.physics.borrow().part_cframe(root).unwrap_or_else(|| {
                    match root_part.get_property("CFrame") {
                        Some(Variant::CFrame(cframe)) => cframe,
                        _ => CFrame::IDENTITY,
                    }
                });
                let current_yaw = Self::yaw_of(current);
                let target_yaw = facing_yaw.unwrap_or_else(|| (-direction.x).atan2(-direction.z));
                let mut difference = target_yaw - current_yaw;
                while difference > std::f32::consts::PI {
                    difference -= std::f32::consts::TAU;
                }
                while difference < -std::f32::consts::PI {
                    difference += std::f32::consts::TAU;
                }
                let max_turn = self.config.auto_rotate_rate * sim_delta as f32;
                let turn = difference.clamp(-max_turn, max_turn);
                if turn.abs() > 1.0e-7 {
                    let rotation = CFrame::from_orientation(0.0, current_yaw + turn, 0.0);
                    let new_frame = rotation + current.position();
                    self.physics.borrow_mut().set_part_cframe(root, new_frame);
                }
            }
        }
        runtime.move_direction = if direction.magnitude() > 1.0e-6 {
            direction.unit()
        } else {
            Vector3::ZERO
        };
        runtime.move_magnitude = magnitude.clamp(0.0, 1.0);
        if evaluate {
            let speed = self.effective_speed(humanoid, runtime);
            let target = runtime.move_direction * speed;
            self.set_move_velocity(runtime, target);
        }
        self.set_vector(humanoid, "MoveDirection", runtime.move_direction);
    }

    fn set_move_velocity(&mut self, runtime: &HumanoidRuntime, target: Vector3) {
        let Some(root) = runtime.root else {
            return;
        };
        let state = runtime.state;
        let standing = runtime.grounded
            && !matches!(state, state::JUMPING | state::FREEFALL)
            && !matches!(
                state,
                state::SEATED
                    | state::PLATFORM_STANDING
                    | state::DEAD
                    | state::PHYSICS
                    | state::FLYING
            );
        let current = self
            .physics
            .borrow()
            .assembly_linear_velocity(root)
            .unwrap_or(Vector3::ZERO);
        let vertical = if standing { 0.0 } else { current.y };
        let velocity = Vector3::new(target.x, vertical, target.z);
        self.physics
            .borrow_mut()
            .set_assembly_linear_velocity(root, velocity);
    }

    fn velocity_target(&mut self, humanoid: &Instance, runtime: &HumanoidRuntime, takeoff: f32) {
        let Some(root) = runtime.root else {
            return;
        };
        let speed = self.effective_speed(humanoid, runtime);
        let target = runtime.move_direction * speed;
        let velocity = Vector3::new(target.x, takeoff, target.z);
        self.physics
            .borrow_mut()
            .set_assembly_linear_velocity(root, velocity);
    }

    fn post_step(&mut self, sim_delta: f64, signals: &mut Vec<SignalEmission>) {
        let mut humanoids: Vec<Ref> = self.humans.keys().copied().collect();
        humanoids.sort_unstable();
        for humanoid in humanoids {
            let Some(instance) = self.dom.instance(humanoid) else {
                continue;
            };
            let mut runtime = match self.humans.remove(&humanoid) {
                Some(runtime) => runtime,
                None => continue,
            };
            self.post_step_one(&instance, &mut runtime, sim_delta, signals);
            self.humans.insert(humanoid, runtime);
        }
    }

    fn post_step_one(
        &mut self,
        humanoid: &Instance,
        runtime: &mut HumanoidRuntime,
        sim_delta: f64,
        signals: &mut Vec<SignalEmission>,
    ) {
        if runtime.dead {
            return;
        }
        let Some(root_ref) = runtime.root else {
            self.report_speeds(humanoid, runtime, 0.0, signals);
            return;
        };
        let Some(root_part) = self.dom.instance(root_ref) else {
            return;
        };
        let Some(model_ref) = runtime.model else {
            return;
        };
        let Some((cframe, velocity)) = runtime.part_id.and_then(|id| {
            let physics = self.physics.borrow();
            let part = physics.world().part(id)?;
            Some((part.cframe(), part.assembly_linear_velocity()))
        }) else {
            return;
        };
        runtime.in_water = self.in_water(&root_part, cframe.position());
        let root_height = self.root_height(humanoid, &root_part);
        let max_slope = self.max_slope(humanoid);
        let airborne = matches!(runtime.state, state::JUMPING | state::FREEFALL);
        let probe_length = if airborne {
            root_height + 0.01
        } else {
            root_height + self.config.step_height
        };
        let footprint = match root_part.get_property("Size") {
            Some(Variant::Vector3(size)) => size,
            _ => Vector3::new(2.0, 2.0, 1.0),
        };
        let probe = self.probe_floor(cframe.position(), footprint, probe_length, model_ref);
        let grounded;
        let mut floor_line = runtime.floor_line;
        let mut floor_material = MATERIAL_AIR;
        let mut floor_velocity = runtime.last_floor_velocity;
        match Self::floor_result(probe, max_slope) {
            Some((part, top, material, position)) => {
                if airborne || (top - runtime.floor_line).abs() <= self.config.step_height {
                    grounded = true;
                    floor_line = top;
                    floor_material = material;
                    floor_velocity = self.floor_velocity_at(part, position);
                } else if top > runtime.floor_line + self.config.step_height {
                    // A step too high to climb; the old floor still supports.
                    grounded = runtime.grounded;
                } else {
                    grounded = false;
                }
            }
            None => {
                grounded = false;
            }
        }
        let was_grounded = runtime.grounded;
        runtime.grounded = grounded;
        runtime.floor_line = floor_line;
        runtime.floor_material = floor_material;
        runtime.last_floor_velocity = floor_velocity;
        self.set_enum(humanoid, "FloorMaterial", floor_material);

        if Self::bool_property(humanoid, "EvaluateStateMachine", true) {
            self.evaluate_state(humanoid, runtime, grounded, velocity.y, signals);
        }

        // Hold the standing height after the worldstep.
        if runtime.grounded
            && !runtime.in_water
            && !matches!(runtime.state, state::JUMPING | state::FREEFALL)
            && let Some(root) = runtime.root
        {
            let target_y = runtime.floor_line + root_height;
            if (cframe.position().y - target_y).abs() > 1.0e-6 {
                let corrected = CFrame::from_orientation(0.0, Self::yaw_of(cframe), 0.0)
                    + Vector3::new(cframe.position().x, target_y, cframe.position().z);
                self.physics.borrow_mut().set_part_cframe(root, corrected);
            }
            self.physics
                .borrow_mut()
                .set_assembly_linear_velocity(root, Vector3::new(velocity.x, 0.0, velocity.z));
            let _ = was_grounded;
        }
        self.post_move_to(humanoid, runtime, sim_delta, signals);
        let actual_speed = Vector3::new(velocity.x, 0.0, velocity.z).magnitude();
        self.report_speeds(humanoid, runtime, actual_speed, signals);
    }

    /// The climbable surface directly in front of the torso, when the move
    /// request points into it.
    fn climb_contact(&self, humanoid: &Instance, runtime: &HumanoidRuntime) -> Option<Ref> {
        let direction = runtime.move_direction;
        if direction.magnitude() <= 1.0e-6 {
            return None;
        }
        let model = humanoid.parent()?;
        let model_ref = model.referent();
        let torso = character::find_part(&model, "Torso").unwrap_or(model);
        let cframe = self
            .physics
            .borrow()
            .part_cframe(torso.referent())
            .or_else(|| match torso.get_property("CFrame") {
                Some(Variant::CFrame(cframe)) => Some(cframe),
                _ => None,
            })?;
        let origin = cframe.position() + Vector3::new(0.0, 0.5, 0.0);
        let filter = QueryFilter {
            exclude: vec![model_ref],
            ..QueryFilter::default()
        };
        let hit = self
            .physics
            .borrow()
            .raycast_current(origin, direction.unit() * 0.75, &filter)
            .ok()
            .flatten()?;
        if hit.normal.dot(direction) >= 0.0 {
            return None;
        }
        let part = self.dom.instance(hit.instance)?;
        let climbable = part.class_name() == "TrussPart"
            || matches!(part.get_attribute("Climbable"), Some(Variant::Bool(true)));
        let _ = runtime;
        climbable.then_some(hit.instance)
    }

    fn evaluate_state(
        &mut self,
        humanoid: &Instance,
        runtime: &mut HumanoidRuntime,
        grounded: bool,
        vertical_velocity: f32,
        signals: &mut Vec<SignalEmission>,
    ) {
        let referent = humanoid.referent();
        let current = runtime.state;
        if matches!(current, state::DEAD | state::PHYSICS | state::FLYING) {
            return;
        }
        let elapsed = self.now() - runtime.state_started;
        let platform = Self::bool_property(humanoid, "PlatformStand", false);
        let sit = Self::bool_property(humanoid, "Sit", false);
        let seat = seat_part(humanoid, &self.dom);
        let mut next = None;
        let climb = self.climb_contact(humanoid, runtime);
        if platform {
            next = Some(state::PLATFORM_STANDING);
        } else if sit || seat.is_some() {
            next = Some(state::SEATED);
        } else if climb.is_some() {
            next = Some(state::CLIMBING);
        } else if runtime.in_water {
            if runtime.enabled[state::SWIMMING as usize] {
                next = Some(state::SWIMMING);
            }
        } else if current == state::SWIMMING {
            next = Some(if grounded {
                state::RUNNING
            } else {
                state::FREEFALL
            });
        } else if current == state::FALLING_DOWN {
            if elapsed + TIMER_EPSILON >= self.config.falling_down_time {
                next = Some(state::GETTING_UP);
            }
        } else if current == state::RAGDOLL {
            if elapsed + TIMER_EPSILON >= self.config.ragdoll_time
                && runtime.enabled[state::GETTING_UP as usize]
            {
                next = Some(state::GETTING_UP);
            }
        } else if current == state::GETTING_UP {
            if elapsed + TIMER_EPSILON >= self.config.getting_up_time {
                next = Some(if grounded {
                    state::RUNNING
                } else {
                    state::FREEFALL
                });
            }
        } else if current == state::SEATED {
            if !sit && seat.is_none() {
                next = Some(if grounded {
                    state::RUNNING
                } else {
                    state::FREEFALL
                });
            }
        } else if grounded {
            if current == state::LANDED && elapsed + TIMER_EPSILON < self.config.landed_time {
                next = None;
            } else if matches!(current, state::JUMPING | state::FREEFALL) {
                next = Some(state::LANDED);
            } else {
                next = Some(state::RUNNING);
            }
        } else if (current == state::JUMPING
            && (vertical_velocity <= 0.0
                || elapsed + TIMER_EPSILON >= self.config.jumping_max_time))
            || (!grounded
                && matches!(
                    current,
                    state::RUNNING
                        | state::LANDED
                        | state::GETTING_UP
                        | state::SEATED
                        | state::PLATFORM_STANDING
                        | state::SWIMMING
                        | state::CLIMBING
                ))
        {
            next = Some(state::FREEFALL);
        }
        if let Some(next) = next
            && runtime.enabled[next as usize]
        {
            self.enter_state(referent, runtime, next, seat, signals);
        }
    }

    fn post_move_to(
        &mut self,
        humanoid: &Instance,
        runtime: &mut HumanoidRuntime,
        _sim_delta: f64,
        signals: &mut Vec<SignalEmission>,
    ) {
        let referent = humanoid.referent();
        let Some(move_to) = runtime.move_to.clone() else {
            return;
        };
        let root_position = runtime
            .part_id
            .and_then(|id| {
                self.physics
                    .borrow()
                    .world()
                    .part(id)
                    .map(|part| part.cframe().position())
            })
            .unwrap_or(Vector3::ZERO);
        let goal = match move_to.part {
            Some(part_ref) => self
                .dom
                .instance(part_ref)
                .and_then(|part| match part.get_property("CFrame") {
                    Some(Variant::CFrame(cframe)) => {
                        Some((cframe * CFrame::from_position(move_to.object_point)).position())
                    }
                    _ => None,
                })
                .unwrap_or(move_to.goal),
            None => move_to.goal,
        };
        let mut delta = goal - root_position;
        delta.y = 0.0;
        if delta.magnitude() <= self.config.move_to_reach + 1.0e-4 {
            runtime.move_to = None;
            runtime.move_direction = Vector3::ZERO;
            runtime.move_magnitude = 0.0;
            self.set_vector(humanoid, "MoveDirection", Vector3::ZERO);
            signals.push(state_signal(
                referent,
                "MoveToFinished",
                vec![EventArg::Value(Variant::Bool(true))],
            ));
        } else if self.now() - move_to.started + TIMER_EPSILON >= self.config.move_to_timeout {
            runtime.move_to = None;
            runtime.move_direction = Vector3::ZERO;
            runtime.move_magnitude = 0.0;
            self.set_vector(humanoid, "MoveDirection", Vector3::ZERO);
            signals.push(state_signal(
                referent,
                "MoveToFinished",
                vec![EventArg::Value(Variant::Bool(false))],
            ));
        }
    }

    fn report_speeds(
        &self,
        humanoid: &Instance,
        runtime: &mut HumanoidRuntime,
        actual_speed: f32,
        signals: &mut Vec<SignalEmission>,
    ) {
        let referent = humanoid.referent();
        let running = if matches!(runtime.state, state::RUNNING | state::LANDED) {
            actual_speed
        } else {
            0.0
        };
        let change = (running - runtime.reported_running).abs();
        if change >= 0.01
            || (runtime.force_speed_report
                && matches!(runtime.state, state::RUNNING | state::LANDED))
        {
            runtime.reported_running = running;
            runtime.force_speed_report = false;
            signals.push(state_signal(
                referent,
                "Running",
                vec![EventArg::Value(Variant::Float32(running))],
            ));
        }
        let walk_speed = Self::float_property(humanoid, "WalkSpeed", 16.0).max(0.0);
        let swimming = if runtime.state == state::SWIMMING {
            walk_speed * self.config.swim_speed_factor * runtime.move_magnitude
        } else {
            0.0
        };
        if (swimming - runtime.reported_swimming).abs() >= 0.01 {
            runtime.reported_swimming = swimming;
            signals.push(state_signal(
                referent,
                "Swimming",
                vec![EventArg::Value(Variant::Float32(swimming))],
            ));
        }
        let climbing = if runtime.state == state::CLIMBING {
            walk_speed * self.config.climb_speed_factor
        } else {
            0.0
        };
        if (climbing - runtime.reported_climbing).abs() >= 0.01 {
            runtime.reported_climbing = climbing;
            signals.push(state_signal(
                referent,
                "Climbing",
                vec![EventArg::Value(Variant::Float32(climbing))],
            ));
        }
    }

    fn finish_touches(&mut self, output: &mut PhysicsStepOutput) {
        if output.touches.is_empty() {
            return;
        }
        let mut extra = Vec::new();
        for touch in &output.touches {
            if touch.kind != rbx_script::TouchKind::Touched {
                continue;
            }
            let Some(part) = self.dom.instance(touch.part) else {
                continue;
            };
            let Some(other) = self.dom.instance(touch.other) else {
                continue;
            };
            // Humanoid.Touched for a character part touched by a non-character
            // part.
            if let Some((humanoid, character_model)) = self.owner_humanoid(&part)
                && !other.is_descendant_of(&character_model)
                && other.referent() != character_model.referent()
            {
                extra.push(state_signal(
                    humanoid,
                    "Touched",
                    vec![
                        EventArg::Instance(Some(other.referent())),
                        EventArg::Instance(Some(part.referent())),
                    ],
                ));
            }
            self.maybe_change_team(&part, &other, &mut extra);
            self.maybe_change_team(&other, &part, &mut extra);
        }
        output.signals.extend(extra);
    }

    fn owner_humanoid(&self, part: &Instance) -> Option<(Ref, Instance)> {
        let mut current = part.parent();
        while let Some(node) = current {
            if node.is_a("Model") {
                if let Some(humanoid) = character::find_humanoid(&node) {
                    return Some((humanoid.referent(), node));
                }
                return None;
            }
            current = node.parent();
        }
        None
    }

    fn maybe_change_team(
        &mut self,
        spawn: &Instance,
        character_part: &Instance,
        _signals: &mut Vec<SignalEmission>,
    ) {
        if !spawn.is_a("SpawnLocation")
            || !Self::bool_property(spawn, "AllowTeamChangeOnTouch", false)
            || !Self::bool_property(spawn, "Enabled", true)
        {
            return;
        }
        let Some((_humanoid, character_model)) = self.owner_humanoid(character_part) else {
            return;
        };
        let Some(players) = self.players_service() else {
            return;
        };
        let team_color = character::brick_color_property(spawn, "TeamColor");
        let neutral = Self::bool_property(spawn, "Neutral", true);
        for player in players.children() {
            if !player.is_a("Player") {
                continue;
            }
            let current = match player.get_property("Character") {
                Some(Variant::Ref(referent)) => referent,
                _ => None,
            };
            if current != Some(character_model.referent()) {
                continue;
            }
            if character::brick_color_property(&player, "TeamColor") == team_color
                && Self::bool_property(&player, "Neutral", false) == neutral
            {
                return;
            }
            self.quiet_set(&player, "TeamColor", Variant::BrickColor(team_color));
            self.quiet_set(&player, "Neutral", Variant::Bool(neutral));
            let team = self
                .dom
                .root()
                .find_service("Teams")
                .ok()
                .flatten()
                .and_then(|teams| {
                    teams.children().into_iter().find(|team| {
                        team.is_a("Team")
                            && character::brick_color_property(team, "TeamColor") == team_color
                    })
                });
            self.quiet_set(
                &player,
                "Team",
                Variant::Ref(team.as_ref().map(Instance::referent)),
            );
            return;
        }
    }

    fn learn_players(&mut self, signals: &mut Vec<SignalEmission>) {
        let Some(players) = self.players_service() else {
            return;
        };
        let auto_loads = Self::bool_property(&players, "CharacterAutoLoads", true);
        let mut alive = HashSet::new();
        for player in players.children() {
            if !player.is_a("Player") {
                continue;
            }
            let referent = player.referent();
            alive.insert(referent);
            if !self.players.insert(referent) {
                continue;
            }
            self.assign_team(&player);
            if auto_loads && let Err(error) = self.load_character_into(&player, signals) {
                let _ = error;
            }
        }
        let removed: Vec<Ref> = self
            .players
            .iter()
            .copied()
            .filter(|referent| !alive.contains(referent))
            .collect();
        for referent in removed {
            self.players.remove(&referent);
            self.respawns.remove(&referent);
            let Some(player) = self.dom.instance(referent) else {
                continue;
            };
            if let Some(character) = self.character_of(&player) {
                signals.push(state_signal(
                    referent,
                    "CharacterRemoving",
                    vec![EventArg::Instance(Some(character.referent()))],
                ));
                let _ = character.set_parent(None);
            }
        }
    }

    fn assign_team(&mut self, player: &Instance) {
        if let Some(Variant::Ref(Some(_))) = player.get_property("Team") {
            return;
        }
        let Some(teams) = self.dom.root().find_service("Teams").ok().flatten() else {
            self.set_bool(player, "Neutral", true);
            return;
        };
        let players = self.players_service().map(|players| players.children());
        let candidates: Vec<Instance> = teams
            .children()
            .into_iter()
            .filter(|team| team.is_a("Team") && Self::bool_property(team, "AutoAssignable", false))
            .collect();
        let mut best: Option<(usize, Instance)> = None;
        for team in candidates {
            let count = players
                .as_ref()
                .map(|players| {
                    players
                        .iter()
                        .filter(|player| {
                            player.is_a("Player")
                                && matches!(
                                    player.get_property("Team"),
                                    Some(Variant::Ref(Some(current))) if current == team.referent()
                                )
                        })
                        .count()
                })
                .unwrap_or(0);
            if best
                .as_ref()
                .is_none_or(|(best_count, _)| count < *best_count)
            {
                best = Some((count, team));
            }
        }
        if let Some((_, team)) = best {
            let color = character::brick_color_property(&team, "TeamColor");
            self.quiet_set(player, "Team", Variant::Ref(Some(team.referent())));
            self.quiet_set(player, "TeamColor", Variant::BrickColor(color));
            self.quiet_set(player, "Neutral", Variant::Bool(false));
        } else {
            self.set_bool(player, "Neutral", true);
        }
    }

    fn character_of(&self, player: &Instance) -> Option<Instance> {
        match player.get_property("Character") {
            Some(Variant::Ref(referent)) => {
                referent.and_then(|referent| self.dom.instance(referent))
            }
            _ => None,
        }
    }

    fn process_respawns(&mut self, now: f64, signals: &mut Vec<SignalEmission>) {
        let due: Vec<Ref> = self
            .respawns
            .iter()
            .filter(|(_, time)| now + 1.0e-9 >= **time)
            .map(|(player, _)| *player)
            .collect();
        for player_ref in due {
            self.respawns.remove(&player_ref);
            let Some(player) = self.dom.instance(player_ref) else {
                continue;
            };
            if let Some(old) = self.character_of(&player) {
                signals.push(state_signal(
                    player_ref,
                    "CharacterRemoving",
                    vec![EventArg::Instance(Some(old.referent()))],
                ));
                let _ = self.dom.without_event_observer(|| old.set_parent(None));
            }
            self.clear_player_character(&player, signals);
            let auto_loads = self
                .players_service()
                .map(|players| Self::bool_property(&players, "CharacterAutoLoads", true))
                .unwrap_or(false);
            if auto_loads && let Err(error) = self.load_character_into(&player, signals) {
                let _ = error;
            }
        }
    }

    fn process_forcefields(&mut self, now: f64) {
        let mut alive = Vec::new();
        for (referent, expiry) in std::mem::take(&mut self.forcefields) {
            if now + 1.0e-9 >= expiry {
                if let Some(forcefield) = self.dom.instance(referent) {
                    let _ = self.dom.without_event_observer(|| forcefield.destroy());
                }
            } else {
                alive.push((referent, expiry));
            }
        }
        self.forcefields = alive;
    }

    fn clear_player_character(&mut self, player: &Instance, signals: &mut Vec<SignalEmission>) {
        let current = player.get_property("Character");
        if matches!(current, Some(Variant::Ref(None)) | None) {
            return;
        }
        let dom = Rc::clone(&self.dom);
        dom.without_event_observer(|| {
            let _ = player.load_property("Character", Variant::Ref(None));
        });
        signals.push(changed_signal(player.referent(), "Character"));
    }

    fn store_player_character(
        &mut self,
        player: &Instance,
        character: Option<Ref>,
        signals: &mut Vec<SignalEmission>,
    ) {
        let dom = Rc::clone(&self.dom);
        dom.without_event_observer(|| {
            let _ = player.load_property("Character", Variant::Ref(character));
        });
        if let Some(character) = character {
            signals.push(state_signal(
                player.referent(),
                "CharacterAdded",
                vec![EventArg::Instance(Some(character))],
            ));
        }
        signals.push(changed_signal(player.referent(), "Character"));
    }
}

fn seat_part(humanoid: &Instance, dom: &Dom) -> Option<Ref> {
    let referent = match humanoid.get_property("SeatPart") {
        Some(Variant::Ref(referent)) => referent?,
        _ => return None,
    };
    let seat = dom.instance(referent)?;
    let class = seat.class_name();
    let valid = class == "Seat" || class == "VehicleSeat";
    let workspace = character::workspace(dom);
    let anchored = workspace
        .as_ref()
        .is_some_and(|workspace| seat.is_descendant_of(workspace));
    (valid && anchored).then_some(referent)
}

// -- Character lifecycle ----------------------------------------------------

impl CharacterSystem {
    fn floor_velocity_at(&self, part: Ref, position: Vector3) -> Vector3 {
        let id = self.physics.borrow().part_id(part);
        let Some(id) = id else {
            return Vector3::ZERO;
        };
        self.physics
            .borrow_mut()
            .world_mut()
            .velocity_at_position(id, position)
            .unwrap_or(Vector3::ZERO)
    }

    /// Chooses an eligible `SpawnLocation` for a player.
    fn select_spawn(&mut self, player: &Instance) -> Option<Instance> {
        let workspace = self.workspace()?;
        let player_team = character::brick_color_property(player, "TeamColor");
        if let Some(Variant::Ref(Some(referent))) = player.get_property("RespawnLocation")
            && let Some(spawn) = self.dom.instance(referent)
            && spawn.is_descendant_of(&workspace)
            && Self::bool_property(&spawn, "Enabled", true)
            && character::spawn_team_eligible(&spawn, player_team)
        {
            return Some(spawn);
        }
        let mut candidates: Vec<Instance> = workspace
            .descendants()
            .into_iter()
            .filter(|descendant| descendant.is_a("SpawnLocation"))
            .filter(|spawn| Self::bool_property(spawn, "Enabled", true))
            .filter(|spawn| character::spawn_team_eligible(spawn, player_team))
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let sample = self.random.next();
        let index = ((sample * candidates.len() as f64).floor() as usize).min(candidates.len() - 1);
        Some(candidates.swap_remove(index))
    }

    /// Builds and schedules a player's character.
    ///
    /// The model is left detached; the host's finish pass parents it after
    /// the frame's signal drain.
    fn load_character_into(
        &mut self,
        player: &Instance,
        signals: &mut Vec<SignalEmission>,
    ) -> Result<(), CharacterError> {
        if self.kind != ScriptContextKind::Server {
            return Err(CharacterError::Rejected(
                "LoadCharacter is only available on the server".to_owned(),
            ));
        }
        if !player.is_a("Player") {
            return Err(CharacterError::InvalidArgument(
                "LoadCharacter expects a Player".to_owned(),
            ));
        }
        let name = player.name();
        let dom = Rc::clone(&self.dom);

        // 1-2: remove the old character.
        if let Some(old) = self.character_of(player) {
            signals.push(state_signal(
                player.referent(),
                "CharacterRemoving",
                vec![EventArg::Instance(Some(old.referent()))],
            ));
            let _ = dom.without_event_observer(|| old.set_parent(None));
            dom.without_event_observer(|| {
                let _ = player.load_property("Character", Variant::Ref(None));
            });
        }

        // 5: clear the player's runtime containers. The engine owns the
        // `Backpack` and `StarterGear` folders, so they exist even with an
        // empty StarterPack.
        let backpack = ensure_player_folder(&dom, player, "Backpack")?;
        let _starter_gear = ensure_player_folder(&dom, player, "StarterGear")?;
        for container_name in ["Backpack", "PlayerGui"] {
            if let Some(container) = player.find_first_child(container_name, false) {
                for child in container.children() {
                    let _ = dom.without_event_observer(|| child.destroy());
                }
            }
        }
        copy_starter_pack(&dom, &backpack)?;
        // A respawn repopulates `PlayerGui` from `StarterGui`; the initial
        // player creation does the same before the join snapshot.
        super::gui::copy_starter_gui(&dom, player).map_err(character::reject)?;

        let starter_player = dom.root().find_service("StarterPlayer").ok().flatten();
        let starter_character = starter_player
            .as_ref()
            .and_then(|starter| starter.find_first_child("StarterCharacter", false));
        let custom = starter_character.is_some();
        // The joining player's avatar: an explicit description from
        // `LoadCharacterWithHumanoidDescription` wins, then the description
        // fetched for the nominated user. A `StarterCharacter` replaces both.
        let pending = self.pending_descriptions.remove(&player.referent());
        let appearance = if custom {
            None
        } else {
            self.avatar
                .as_mut()
                .and_then(|host| host.appearance_for_player(player_user_id(player)))
        };
        let avatar_rig = appearance.as_ref().map(|appearance| appearance.rig_type);
        let description = pending.or_else(|| {
            appearance
                .as_ref()
                .map(|appearance| appearance.description())
        });
        let model = match starter_character {
            Some(starter) => {
                let model = starter
                    .clone_instance()
                    .map_err(character::reject)?
                    .ok_or_else(|| {
                        CharacterError::Rejected("StarterCharacter could not be cloned".to_owned())
                    })?;
                model.set_name(&name).map_err(character::reject)?;
                model
            }
            None => match &description {
                Some(fields) => avatar::create_character(
                    &dom,
                    &name,
                    avatar_rig.unwrap_or(1),
                    fields,
                    self.content.as_ref(),
                )?,
                None => character::build_default_character(&dom, &name)?,
            },
        };
        let humanoid = character::find_humanoid(&model).ok_or_else(|| {
            CharacterError::Rejected(
                "StarterCharacter has no Humanoid; no character was created".to_owned(),
            )
        })?;
        if let Some(fields) = &description
            && !custom
        {
            self.applied_descriptions
                .insert(humanoid.referent(), fields.clone());
        }
        let root = character::find_root(&model).ok_or_else(|| {
            CharacterError::Rejected("the character has no HumanoidRootPart".to_owned())
        })?;
        let humanoid_ref = humanoid.referent();
        let rig_type = Self::enum_property(&humanoid, "RigType", 0);

        // Scripts the place supplies in `StarterCharacterScripts` are cloned
        // into the character before the default avatar scripts are considered.
        super::character_scripts::copy_starter_character_scripts(
            &dom,
            &model,
            starter_player.as_ref(),
            false,
        )
        .map_err(|error| CharacterError::Rejected(error.to_string()))?;
        if let Some(scripts) = self.character_scripts.clone() {
            scripts
                .install_defaults(&dom, &model, rig_type)
                .map_err(|error| CharacterError::Rejected(error.to_string()))?;
        }

        // Spawn-time defaults from StarterPlayer and the Player.
        if !custom {
            self.apply_spawn_defaults(&humanoid, player, starter_player.as_ref());
        }
        if let Some(starter_humanoid) = starter_player.as_ref().and_then(|starter| {
            starter
                .find_first_child("StarterHumanoid", false)
                .filter(|humanoid| humanoid.is_a("Humanoid"))
        }) && !custom
        {
            self.copy_starter_humanoid(&humanoid, &starter_humanoid);
        }
        let max_health = self.max_health(&humanoid);
        self.quiet_set(&humanoid, "Health", Variant::Float32(max_health));
        if humanoid.get_property("HipHeight").is_none() {
            let hip_height = if rig_type == 1 { 2.0 } else { 0.0 };
            self.quiet_set(&humanoid, "HipHeight", Variant::Float32(hip_height));
        }
        self.quiet_set(
            &humanoid,
            "FloorMaterial",
            Variant::Enum(EnumValue(MATERIAL_AIR)),
        );
        self.quiet_set(&humanoid, "MoveDirection", Variant::Vector3(Vector3::ZERO));
        self.quiet_set(&humanoid, "RootPart", Variant::Ref(Some(root.referent())));
        let primary = if rig_type == 1 {
            root.referent()
        } else {
            character::find_part(&model, "Head")
                .map(|head| head.referent())
                .unwrap_or_else(|| root.referent())
        };
        self.quiet_set(&model, "PrimaryPart", Variant::Ref(Some(primary)));

        let root_size_y = match root.get_property("Size") {
            Some(Variant::Vector3(size)) => size.y,
            _ => 2.0,
        };
        let hip_height = Self::float_property(&humanoid, "HipHeight", 0.0);
        let leg_length = if rig_type == 1 {
            0.0
        } else {
            character::find_part(&model, "Left Leg")
                .and_then(|leg| match leg.get_property("Size") {
                    Some(Variant::Vector3(size)) => Some(size.y),
                    _ => None,
                })
                .unwrap_or(2.0)
        };
        let height = character::root_height(rig_type, root_size_y, hip_height, leg_length);

        // 8: choose the spawn and place the model.
        let spawn = self.select_spawn(player);
        let (root_frame, forcefield_duration) = match &spawn {
            Some(spawn) => {
                let frame = SpawnFrame::new(spawn);
                let u_x = self.random.next();
                let u_z = self.random.next();
                (
                    frame.root_frame(height, &self.config, u_x, u_z),
                    Some(character::spawn_duration(
                        spawn,
                        self.config.default_forcefield_duration,
                    )),
                )
            }
            None => (CFrame::from_position(self.config.fallback_spawn), None),
        };
        let current_root = match root.get_property("CFrame") {
            Some(Variant::CFrame(cframe)) => cframe,
            _ => CFrame::IDENTITY,
        };
        character::place_model(&model, &root, root_frame)?;
        let _ = current_root;

        // 4-6: the new model is visible to handlers but still unparented.
        self.store_player_character(player, Some(model.referent()), signals);
        signals.push(state_signal(
            player.referent(),
            "CharacterAppearanceLoaded",
            vec![EventArg::Instance(Some(model.referent()))],
        ));

        // 3.11.4: the spawn forcefield exists with the character.
        if let Some(duration) = forcefield_duration
            && duration > 0
        {
            let forcefield = character::create(&dom, "ForceField")?;
            character::set(
                &forcefield,
                "Name",
                Variant::String("ForceField".to_owned()),
            )?;
            character::set(&forcefield, "Visible", Variant::Bool(true))?;
            forcefield
                .set_parent(Some(&model))
                .map_err(character::reject)?;
            self.forcefields
                .push((forcefield.referent(), self.now() + f64::from(duration)));
        }
        self.pending_parents.push(model.referent());
        self.pending_character_links
            .push((player.referent(), model.referent()));

        // The controller knows the character immediately; it starts airborne
        // above the spawn drop.
        let started = self.now();
        let runtime = self.humans.entry(humanoid_ref).or_default();
        runtime.model = Some(model.referent());
        runtime.root = Some(root.referent());
        runtime.part_id = None;
        runtime.grounded = false;
        runtime.state = state::FREEFALL;
        runtime.state_started = started;
        runtime.dead = false;
        Ok(())
    }

    fn apply_spawn_defaults(
        &self,
        humanoid: &Instance,
        player: &Instance,
        starter_player: Option<&Instance>,
    ) {
        let starter = |property: &str| -> Option<Variant> {
            starter_player.and_then(|starter| starter.get_property(property))
        };
        let number = |property: &str, fallback: f32| -> f32 {
            match starter(property) {
                Some(Variant::Float32(value)) => value,
                Some(Variant::Float64(value)) => value as f32,
                Some(Variant::Int32(value)) => value as f32,
                _ => fallback,
            }
        };
        let boolean = |property: &str, fallback: bool| -> bool {
            match starter(property) {
                Some(Variant::Bool(value)) => value,
                _ => fallback,
            }
        };
        let player_auto_jump = match player.get_property("AutoJumpEnabled") {
            Some(Variant::Bool(value)) => Some(value),
            _ => None,
        };
        let auto_jump = player_auto_jump.unwrap_or_else(|| boolean("AutoJumpEnabled", true));
        let classic_death = boolean("ClassicDeath", true);
        let break_joints = if classic_death {
            boolean("CharacterBreakJointsOnDeath", true)
        } else {
            false
        };
        let display_name = match player.get_property("DisplayName") {
            Some(Variant::String(name)) if !name.is_empty() => name,
            _ => player.name(),
        };
        let values = [
            ("AutoJumpEnabled", Variant::Bool(auto_jump)),
            ("AutoRotate", Variant::Bool(true)),
            ("AutomaticScalingEnabled", Variant::Bool(true)),
            ("BreakJointsOnDeath", Variant::Bool(break_joints)),
            ("CameraOffset", Variant::Vector3(Vector3::ZERO)),
            ("DisplayName", Variant::String(display_name)),
            ("EvaluateStateMachine", Variant::Bool(true)),
            (
                "HealthDisplayDistance",
                Variant::Float32(number("HealthDisplayDistance", 100.0)),
            ),
            ("HealthDisplayType", Variant::Enum(EnumValue(0))),
            (
                "NameDisplayDistance",
                Variant::Float32(number("NameDisplayDistance", 100.0)),
            ),
            ("NameOcclusion", Variant::Enum(EnumValue(2))),
            ("PlatformStand", Variant::Bool(false)),
            ("RequiresNeck", Variant::Bool(true)),
            (
                "JumpHeight",
                Variant::Float32(number("CharacterJumpHeight", 7.2)),
            ),
            (
                "JumpPower",
                Variant::Float32(number("CharacterJumpPower", 50.0)),
            ),
            (
                "MaxSlopeAngle",
                Variant::Float32(number("CharacterMaxSlopeAngle", 89.0)),
            ),
            (
                "UseJumpPower",
                Variant::Bool(boolean("CharacterUseJumpPower", true)),
            ),
            (
                "WalkSpeed",
                Variant::Float32(number("CharacterWalkSpeed", 16.0)),
            ),
            ("Sit", Variant::Bool(false)),
            ("WalkToPoint", Variant::Vector3(Vector3::ZERO)),
        ];
        for (property, value) in values {
            self.quiet_set(humanoid, property, value);
        }
        self.quiet_set(player, "AutoJumpEnabled", Variant::Bool(auto_jump));
    }

    fn copy_starter_humanoid(&self, target: &Instance, source: &Instance) {
        const COPIED: [&str; 23] = [
            "AutoJumpEnabled",
            "AutoRotate",
            "AutomaticScalingEnabled",
            "BreakJointsOnDeath",
            "CameraOffset",
            "DisplayDistanceType",
            "DisplayName",
            "EvaluateStateMachine",
            "HealthDisplayDistance",
            "HealthDisplayType",
            "HipHeight",
            "JumpHeight",
            "JumpPower",
            "MaxSlopeAngle",
            "NameDisplayDistance",
            "NameOcclusion",
            "PlatformStand",
            "RequiresNeck",
            "RigType",
            "Sit",
            "TargetPoint",
            "UseJumpPower",
            "WalkSpeed",
        ];
        for property in COPIED {
            if let Some(value) = source.get_property(property) {
                self.quiet_set(target, property, value);
            }
        }
    }
}

impl CharacterService for CharacterSystem {
    fn write_humanoid_property(
        &mut self,
        humanoid: Ref,
        property: &str,
        value: &Variant,
    ) -> Result<Option<PropertyOutcome>, CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Ok(None);
        };
        if READ_ONLY_HUMANOID.contains(&property) {
            return Ok(Some(PropertyOutcome {
                action: PropertyWrite::Ignore,
                signals: Vec::new(),
            }));
        }
        let mut signals = Vec::new();
        let action = match property {
            "Health" | "Health_XML" => {
                let value = finite_float(value, property)?;
                let dead = self
                    .humans
                    .get(&humanoid)
                    .is_some_and(|runtime| runtime.dead);
                if dead {
                    return Ok(Some(PropertyOutcome {
                        action: PropertyWrite::Store(Variant::Float32(0.0)),
                        signals,
                    }));
                }
                let max = self.max_health(&instance);
                let new_health = value.max(0.0).min(max);
                if new_health <= 0.0 {
                    self.die(humanoid, &mut signals);
                } else {
                    let current = self.health(&instance);
                    if (current - new_health).abs() > 1.0e-6 {
                        signals.push(state_signal(
                            humanoid,
                            "HealthChanged",
                            vec![EventArg::Value(Variant::Float32(new_health))],
                        ));
                    }
                }
                return Ok(Some(PropertyOutcome {
                    action: PropertyWrite::Store(Variant::Float32(new_health)),
                    signals,
                }));
            }
            "MaxHealth" | "maxHealth" => {
                let value = finite_float(value, property)?.max(0.0);
                let current = self.health(&instance);
                let new_health = current.min(value);
                if (current - new_health).abs() > 1.0e-6 {
                    self.quiet_set(&instance, "Health", Variant::Float32(new_health));
                    signals.push(state_signal(
                        humanoid,
                        "HealthChanged",
                        vec![EventArg::Value(Variant::Float32(new_health))],
                    ));
                }
                if new_health <= 0.0 {
                    self.die(humanoid, &mut signals);
                }
                return Ok(Some(PropertyOutcome {
                    action: PropertyWrite::Store(Variant::Float32(value)),
                    signals,
                }));
            }
            "JumpPower" | "JumpHeight" => {
                let value = finite_float(value, property)?.clamp(0.0, 1000.0);
                PropertyWrite::Store(Variant::Float32(value))
            }
            "MaxSlopeAngle" => {
                let value = finite_float(value, property)?.clamp(0.0, 89.0);
                PropertyWrite::Store(Variant::Float32(value))
            }
            "WalkSpeed" => {
                let value = finite_float(value, property)?.max(0.0);
                PropertyWrite::Store(Variant::Float32(value))
            }
            "HipHeight" => {
                let value = finite_float(value, property)?;
                PropertyWrite::Store(Variant::Float32(value))
            }
            "Jump" => {
                let requested = matches!(value, Variant::Bool(true));
                if self.kind == ScriptContextKind::Client {
                    self.intent_jump = requested;
                    self.emit_intent();
                }
                PropertyWrite::Store(Variant::Bool(requested))
            }
            "WalkToPoint" => {
                let mut runtime = self.humans.remove(&humanoid).unwrap_or_default();
                self.cancel_move_to(&mut runtime, &mut signals, humanoid);
                self.humans.insert(humanoid, runtime);
                PropertyWrite::Store(value.clone())
            }
            "WalkToPart" => {
                let mut runtime = self.humans.remove(&humanoid).unwrap_or_default();
                self.cancel_move_to(&mut runtime, &mut signals, humanoid);
                self.humans.insert(humanoid, runtime);
                PropertyWrite::Store(value.clone())
            }
            _ => return Ok(None),
        };
        Ok(Some(PropertyOutcome { action, signals }))
    }

    fn write_player_property(
        &mut self,
        player: Ref,
        property: &str,
        value: &Variant,
    ) -> Result<Option<PropertyOutcome>, CharacterError> {
        if property != "Character" {
            return Ok(None);
        }
        let Some(instance) = self.dom.instance(player) else {
            return Ok(None);
        };
        let mut signals = Vec::new();
        let new_character = match value {
            Variant::Ref(referent) => *referent,
            Variant::String(name) if name.is_empty() => None,
            _ => {
                return Err(CharacterError::InvalidArgument(
                    "Character expects a Model or nil".to_owned(),
                ));
            }
        };
        if let Some(old) = self.character_of(&instance)
            && Some(old.referent()) != new_character
        {
            signals.push(state_signal(
                player,
                "CharacterRemoving",
                vec![EventArg::Instance(Some(old.referent()))],
            ));
            let _ = old.set_parent(None);
        }
        self.store_player_character(&instance, new_character, &mut signals);
        Ok(Some(PropertyOutcome {
            action: PropertyWrite::Handled,
            signals,
        }))
    }

    fn base_part_property_written(
        &mut self,
        part: Ref,
        property: &str,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        if property != "CFrame" {
            return Ok(Vec::new());
        }
        let mut signals = Vec::new();
        let humanoids: Vec<Ref> = self.humans.keys().copied().collect();
        for humanoid in humanoids {
            let mut runtime = match self.humans.remove(&humanoid) {
                Some(runtime) => runtime,
                None => continue,
            };
            if runtime.root == Some(part) {
                self.cancel_move_to(&mut runtime, &mut signals, humanoid);
            }
            self.humans.insert(humanoid, runtime);
        }
        Ok(signals)
    }

    fn humanoid_move(
        &mut self,
        humanoid: Ref,
        direction: Vector3,
        relative_to_camera: bool,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Err(CharacterError::InvalidArgument(
                "Move expects a live Humanoid".to_owned(),
            ));
        };
        let mut signals = Vec::new();
        let mut runtime = self.humans.remove(&humanoid).unwrap_or_default();
        self.cancel_move_to(&mut runtime, &mut signals, humanoid);
        let (direction, magnitude) = self.move_request(&runtime, direction, relative_to_camera);
        runtime.move_direction = direction;
        runtime.move_magnitude = magnitude;
        runtime.force_speed_report = true;
        self.set_vector(&instance, "MoveDirection", direction);
        self.humans.insert(humanoid, runtime);
        if self.kind == ScriptContextKind::Client {
            self.intent_movement = direction * magnitude;
            self.emit_intent();
        }
        Ok(signals)
    }

    fn humanoid_move_to(
        &mut self,
        humanoid: Ref,
        location: Vector3,
        part: Option<Ref>,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Err(CharacterError::InvalidArgument(
                "MoveTo expects a live Humanoid".to_owned(),
            ));
        };
        let object_point = if let Some(part) = part {
            let Some(base_part) = self.dom.instance(part) else {
                return Err(CharacterError::InvalidArgument(
                    "MoveTo's part is not a live BasePart".to_owned(),
                ));
            };
            if !base_part.is_a("BasePart") {
                return Err(CharacterError::InvalidArgument(
                    "MoveTo's second argument must be a BasePart".to_owned(),
                ));
            }
            match base_part.get_property("CFrame") {
                Some(Variant::CFrame(cframe)) => cframe.point_to_object_space(location),
                _ => location,
            }
        } else {
            location
        };
        self.quiet_set(&instance, "WalkToPoint", Variant::Vector3(location));
        self.quiet_set(&instance, "WalkToPart", Variant::Ref(part));
        let mut runtime = self.humans.remove(&humanoid).unwrap_or_default();
        runtime.move_to = Some(MoveToState {
            goal: location,
            part,
            object_point,
            started: self.now(),
        });
        runtime.move_direction = Vector3::ZERO;
        runtime.move_magnitude = 1.0;
        runtime.force_speed_report = true;
        self.humans.insert(humanoid, runtime);
        Ok(Vec::new())
    }

    fn humanoid_change_state(
        &mut self,
        humanoid: Ref,
        new_state: u32,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Err(CharacterError::InvalidArgument(
                "ChangeState expects a live Humanoid".to_owned(),
            ));
        };
        let mut signals = Vec::new();
        let mut runtime = self.humans.remove(&humanoid).unwrap_or_default();
        let current = runtime.state;
        if !state::is_enterable(new_state) || new_state == current {
            self.humans.insert(humanoid, runtime);
            return Ok(signals);
        }
        if !runtime.enabled[new_state as usize] {
            self.humans.insert(humanoid, runtime);
            return Ok(signals);
        }
        match new_state {
            state::PLATFORM_STANDING => {
                self.enter_state(humanoid, &mut runtime, state::RUNNING, None, &mut signals);
            }
            state::SWIMMING => {
                self.enter_state(
                    humanoid,
                    &mut runtime,
                    state::GETTING_UP,
                    None,
                    &mut signals,
                );
            }
            state::SEATED => {
                self.quiet_set(&instance, "Sit", Variant::Bool(true));
                self.enter_state(humanoid, &mut runtime, state::SEATED, None, &mut signals);
            }
            state::DEAD => {
                self.humans.insert(humanoid, runtime);
                self.die(humanoid, &mut signals);
                return Ok(signals);
            }
            _ => {
                self.enter_state(humanoid, &mut runtime, new_state, None, &mut signals);
            }
        }
        self.humans.insert(humanoid, runtime);
        Ok(signals)
    }

    fn humanoid_set_state_enabled(
        &mut self,
        humanoid: Ref,
        state_value: u32,
        enabled: bool,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        if !state::is_valid(state_value) || state_value == state::NONE {
            return Ok(Vec::new());
        }
        let runtime = self.runtime_entry(humanoid);
        if runtime.enabled[state_value as usize] == enabled {
            return Ok(Vec::new());
        }
        runtime.enabled[state_value as usize] = enabled;
        Ok(vec![state_signal(
            humanoid,
            "StateEnabledChanged",
            vec![
                state_arg(state_value),
                EventArg::Value(Variant::Bool(enabled)),
            ],
        )])
    }

    fn humanoid_take_damage(
        &mut self,
        humanoid: Ref,
        amount: f32,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Err(CharacterError::InvalidArgument(
                "TakeDamage expects a live Humanoid".to_owned(),
            ));
        };
        if !amount.is_finite() {
            return Err(CharacterError::InvalidArgument(
                "TakeDamage expects a finite amount".to_owned(),
            ));
        }
        let mut signals = Vec::new();
        if self
            .humans
            .get(&humanoid)
            .is_some_and(|runtime| runtime.dead)
        {
            return Ok(signals);
        }
        if self.forcefield_protected(&instance) {
            return Ok(signals);
        }
        let max = self.max_health(&instance);
        let current = self.health(&instance);
        let new_health = (current - amount).clamp(0.0, max);
        if (current - new_health).abs() <= 1.0e-6 {
            return Ok(signals);
        }
        self.quiet_set(&instance, "Health", Variant::Float32(new_health));
        if new_health <= 0.0 {
            signals.push(state_signal(
                humanoid,
                "HealthChanged",
                vec![EventArg::Value(Variant::Float32(0.0))],
            ));
            self.die(humanoid, &mut signals);
        } else {
            signals.push(state_signal(
                humanoid,
                "HealthChanged",
                vec![EventArg::Value(Variant::Float32(new_health))],
            ));
        }
        Ok(signals)
    }

    fn humanoid_get_state(&mut self, humanoid: Ref) -> u32 {
        if self.kind == ScriptContextKind::Client
            && let Some(known) = self.replicated.get(&humanoid)
        {
            return known.state;
        }
        if let Some(runtime) = self.humans.get(&humanoid) {
            return runtime.state;
        }
        if let Some(known) = self.replicated.get(&humanoid) {
            return known.state;
        }
        self.runtime_entry(humanoid).state
    }

    fn humanoid_get_state_enabled(&mut self, humanoid: Ref, value: u32) -> bool {
        if !state::is_valid(value) {
            return false;
        }
        self.runtime_entry(humanoid).enabled[value as usize]
    }

    fn humanoid_get_move_velocity(&mut self, humanoid: Ref) -> Vector3 {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Vector3::ZERO;
        };
        let runtime = self.humans.remove(&humanoid).unwrap_or_default();
        if runtime.root.is_none() {
            self.humans.insert(humanoid, runtime);
            return Vector3::ZERO;
        }
        let speed = self.effective_speed(&instance, &runtime);
        let direction = runtime.move_direction;
        let velocity = direction * speed;
        self.humans.insert(humanoid, runtime);
        velocity
    }

    fn humanoid_get_relative_velocity_at_floor(&mut self, humanoid: Ref) -> Vector3 {
        if self.kind == ScriptContextKind::Client
            && let Some(known) = self.replicated.get(&humanoid)
        {
            return known.velocity;
        }
        let Some(runtime) = self.humans.get(&humanoid) else {
            return self
                .replicated
                .get(&humanoid)
                .map(|known| known.velocity)
                .unwrap_or(Vector3::ZERO);
        };
        let Some(root) = runtime.root else {
            return Vector3::ZERO;
        };
        let floor_velocity = runtime.last_floor_velocity;
        let actual = self
            .physics
            .borrow()
            .assembly_linear_velocity(root)
            .unwrap_or(Vector3::ZERO);
        actual - floor_velocity
    }

    fn player_load_character(
        &mut self,
        player: Ref,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(player) else {
            return Err(CharacterError::InvalidArgument(
                "LoadCharacter expects a live Player".to_owned(),
            ));
        };
        if !instance.is_a("Player") {
            return Err(CharacterError::InvalidArgument(
                "LoadCharacter expects a Player".to_owned(),
            ));
        }
        let mut signals = Vec::new();
        self.load_character_into(&instance, &mut signals)?;
        Ok(signals)
    }

    fn player_load_character_with_description(
        &mut self,
        player: Ref,
        fields: &DescriptionFields,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(player) else {
            return Err(CharacterError::InvalidArgument(
                "LoadCharacterWithHumanoidDescription expects a live Player".to_owned(),
            ));
        };
        if !instance.is_a("Player") {
            return Err(CharacterError::InvalidArgument(
                "LoadCharacterWithHumanoidDescription expects a Player".to_owned(),
            ));
        }
        self.pending_descriptions.insert(player, fields.clone());
        let mut signals = Vec::new();
        self.load_character_into(&instance, &mut signals)?;
        Ok(signals)
    }

    fn humanoid_apply_description(
        &mut self,
        humanoid: Ref,
        fields: &DescriptionFields,
        reset: bool,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(instance) = self.dom.instance(humanoid) else {
            return Err(CharacterError::InvalidArgument(
                "ApplyDescription expects a live Humanoid".to_owned(),
            ));
        };
        let Some(model) = instance.parent() else {
            return Err(CharacterError::Rejected(
                "ApplyDescription requires a character model".to_owned(),
            ));
        };
        avatar::apply_description(&self.dom, &model, fields, reset, self.content.as_ref())?;
        self.applied_descriptions.insert(humanoid, fields.clone());
        Ok(Vec::new())
    }

    fn humanoid_applied_description(
        &mut self,
        humanoid: Ref,
    ) -> Result<Option<DescriptionFields>, CharacterError> {
        Ok(self.applied_descriptions.get(&humanoid).cloned())
    }

    fn humanoid_add_accessory(
        &mut self,
        humanoid: Ref,
        accessory: Ref,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(accessory) = self.dom.instance(accessory) else {
            return Err(CharacterError::InvalidArgument(
                "AddAccessory expects a live Accessory".to_owned(),
            ));
        };
        if !accessory.is_a("Accessory") {
            return Err(CharacterError::InvalidArgument(
                "AddAccessory expects an Accessory".to_owned(),
            ));
        }
        let Some(model) = self
            .dom
            .instance(humanoid)
            .and_then(|humanoid| humanoid.parent())
        else {
            return Err(CharacterError::Rejected(
                "AddAccessory requires a character model".to_owned(),
            ));
        };
        avatar::attach_accessory(&self.dom, &model, &accessory)?;
        Ok(Vec::new())
    }

    fn humanoid_build_rig_from_attachments(
        &mut self,
        humanoid: Ref,
    ) -> Result<Vec<SignalEmission>, CharacterError> {
        let Some(model) = self
            .dom
            .instance(humanoid)
            .and_then(|humanoid| humanoid.parent())
        else {
            return Err(CharacterError::Rejected(
                "BuildRigFromAttachments requires a character model".to_owned(),
            ));
        };
        avatar::build_rig_from_attachments(&self.dom, &model)?;
        Ok(Vec::new())
    }

    fn humanoid_play_emote(
        &mut self,
        humanoid: Ref,
        _name: &str,
    ) -> Result<(bool, Vec<SignalEmission>), CharacterError> {
        Ok((
            false,
            vec![state_signal(
                humanoid,
                "EmoteTriggered",
                vec![
                    EventArg::Value(Variant::Bool(false)),
                    EventArg::Instance(None),
                ],
            )],
        ))
    }

    fn players_description_from_user_id(
        &mut self,
        user_id: i64,
    ) -> Result<Option<DescriptionFields>, CharacterError> {
        let Some(host) = &mut self.avatar else {
            return Err(CharacterError::Rejected(
                "avatar fetching is not available in this host".to_owned(),
            ));
        };
        let appearance = host
            .appearance(user_id)
            .map_err(|error| CharacterError::Rejected(error.message().to_owned()))?;
        Ok(Some(appearance.description()))
    }

    fn players_appearance_info(
        &mut self,
        user_id: i64,
    ) -> Result<Option<AvatarInfoValue>, CharacterError> {
        let Some(host) = &mut self.avatar else {
            return Err(CharacterError::Rejected(
                "avatar fetching is not available in this host".to_owned(),
            ));
        };
        let appearance = host
            .appearance(user_id)
            .map_err(|error| CharacterError::Rejected(error.message().to_owned()))?;
        Ok(Some(appearance.info()))
    }

    fn players_create_humanoid_model(
        &mut self,
        fields: &DescriptionFields,
        rig_type: u32,
    ) -> Result<Option<Ref>, CharacterError> {
        let model = avatar::create_character(
            &self.dom,
            "Character",
            rig_type,
            fields,
            self.content.as_ref(),
        )?;
        Ok(Some(model.referent()))
    }

    fn players_create_humanoid_model_from_user_id(
        &mut self,
        user_id: i64,
    ) -> Result<Option<Ref>, CharacterError> {
        let Some(host) = &mut self.avatar else {
            return Err(CharacterError::Rejected(
                "avatar fetching is not available in this host".to_owned(),
            ));
        };
        let appearance = host
            .appearance(user_id)
            .map_err(|error| CharacterError::Rejected(error.message().to_owned()))?;
        let fields = appearance.description();
        let model = avatar::create_character(
            &self.dom,
            "Character",
            appearance.rig_type,
            &fields,
            self.content.as_ref(),
        )?;
        Ok(Some(model.referent()))
    }
}

impl CharacterSystem {
    fn move_request(
        &self,
        runtime: &HumanoidRuntime,
        requested: Vector3,
        relative_to_camera: bool,
    ) -> (Vector3, f32) {
        let mut direction = if runtime.state == state::SWIMMING {
            requested
        } else {
            Vector3::new(requested.x, 0.0, requested.z)
        };
        if relative_to_camera {
            if runtime.state == state::SWIMMING {
                if let Some(camera) = self.camera_cframe() {
                    direction = camera.vector_to_world_space(direction);
                }
            } else if let Some(yaw) = self.camera_yaw() {
                direction =
                    CFrame::from_orientation(0.0, yaw, 0.0).vector_to_world_space(direction);
            }
        }
        let length = direction.magnitude();
        if !length.is_finite() || length <= 1.0e-6 {
            return (Vector3::ZERO, 0.0);
        }
        (direction.unit(), length.clamp(0.0, 1.0))
    }
}

fn finite_float(value: &Variant, property: &str) -> Result<f32, CharacterError> {
    match value {
        Variant::Float32(value) if value.is_finite() => Ok(*value),
        Variant::Float64(value) if value.is_finite() => Ok(*value as f32),
        Variant::Int32(value) => Ok(*value as f32),
        Variant::Int64(value) => Ok(*value as f32),
        _ => Err(CharacterError::InvalidArgument(format!(
            "{property} expects a finite number"
        ))),
    }
}

/// The `UserId` of a player, or 0 when none is set.
fn player_user_id(player: &Instance) -> i64 {
    match player.get_property("UserId") {
        Some(Variant::Int64(value)) => value,
        Some(Variant::Int32(value)) => i64::from(value),
        Some(Variant::Float64(value)) if value.is_finite() => value as i64,
        _ => 0,
    }
}

/// Returns the player's runtime `Folder` with `name`, creating it if absent.
fn ensure_player_folder(
    dom: &rbx_dom::Dom,
    player: &Instance,
    name: &str,
) -> Result<Instance, CharacterError> {
    if let Some(folder) = player.find_first_child(name, false) {
        return Ok(folder);
    }
    let folder = dom
        .new_instance_with_parent("Folder", Some(player))
        .map_err(character::reject)?;
    character::set(
        &folder,
        "Name",
        rbx_variant::Variant::String(name.to_owned()),
    )?;
    Ok(folder)
}

/// Copies every tool in `StarterPack` into a freshly emptied `Backpack`.
fn copy_starter_pack(dom: &rbx_dom::Dom, backpack: &Instance) -> Result<(), CharacterError> {
    let Some(starter_pack) = dom.root().find_service("StarterPack").ok().flatten() else {
        return Ok(());
    };
    for child in starter_pack.children() {
        if !child.is_a("Tool") && !child.is_a("HopperBin") {
            continue;
        }
        let Some(clone) = child.clone_instance().map_err(character::reject)? else {
            continue;
        };
        clone
            .set_parent(Some(backpack))
            .map_err(character::reject)?;
    }
    Ok(())
}
