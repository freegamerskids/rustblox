//! The engine boundary for `Humanoid` control and the player character
//! lifecycle.
//!
//! `rbx-script` stores ordinary instance properties in the tree but cannot
//! simulate a character: it owns no physics world, no worldstep schedule and
//! no account of which instance is a player. The integration layer supplies a
//! [`CharacterService`] with [`crate::ScriptContext::set_character_service`].
//!
//! Property writes with write rules, methods and the character lifecycle are
//! all delegated to that service. A write returns the value the host should
//! store, so clamping and read-only members stay authoritative in the engine
//! while the stored value still replicates as an ordinary property.
//!
//! Signals a call or a simulation step raises are returned as
//! [`SignalEmission`] values; the host fires them after dropping its service
//! borrow, which keeps a handler free to call back into the service.

use std::error::Error;
use std::fmt;

use rbx_math::Vector3;
use rbx_variant::{Ref, Variant};

use crate::world::SignalEmission;

/// What the host should do with a delegated property write.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyWrite {
    /// Store this value, which may differ from the written one.
    Store(Variant),
    /// The write is valid but has no stored effect; the property keeps its
    /// current value.
    Ignore,
    /// The service already applied the write itself.
    Handled,
}

/// The result of a delegated property write.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyOutcome {
    /// What the host should do with the write.
    pub action: PropertyWrite,
    /// Signals to raise after the write is applied.
    pub signals: Vec<SignalEmission>,
}

/// A failure of the character or player service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterError {
    /// No service is installed in this script context.
    NoService,
    /// An argument is not usable by the service.
    InvalidArgument(String),
    /// The service rejected the operation.
    Rejected(String),
}

impl fmt::Display for CharacterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoService => {
                formatter.write_str("no character service is installed in this script host")
            }
            Self::InvalidArgument(message) => formatter.write_str(message),
            Self::Rejected(message) => formatter.write_str(message),
        }
    }
}

impl Error for CharacterError {}

/// The engine-side `Humanoid`, `Player` and `Players` behaviour.
///
/// Every method takes `&mut self`; the host never calls the service while it
/// holds its own service borrow. Arguments and results are plain datatypes or
/// instance references, never Luau values.
pub trait CharacterService {
    /// Applies a write to a `Humanoid` property.
    ///
    /// Returning `None` leaves the member unhandled, so the host follows the
    /// ordinary stored-property path.
    fn write_humanoid_property(
        &mut self,
        humanoid: Ref,
        property: &str,
        value: &Variant,
    ) -> Result<Option<PropertyOutcome>, CharacterError>;

    /// Applies a write to a `Player` property.
    ///
    /// Returning `None` leaves the member unhandled.
    fn write_player_property(
        &mut self,
        player: Ref,
        property: &str,
        value: &Variant,
    ) -> Result<Option<PropertyOutcome>, CharacterError>;

    /// Notifies the service that a `BasePart` property was written.
    ///
    /// A root-part `CFrame` write cancels an active `MoveTo`.
    fn base_part_property_written(
        &mut self,
        part: Ref,
        property: &str,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:Move`.
    fn humanoid_move(
        &mut self,
        humanoid: Ref,
        direction: Vector3,
        relative_to_camera: bool,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:MoveTo`.
    fn humanoid_move_to(
        &mut self,
        humanoid: Ref,
        location: Vector3,
        part: Option<Ref>,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:ChangeState`.
    fn humanoid_change_state(
        &mut self,
        humanoid: Ref,
        state: u32,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:SetStateEnabled`.
    fn humanoid_set_state_enabled(
        &mut self,
        humanoid: Ref,
        state: u32,
        enabled: bool,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:TakeDamage`.
    fn humanoid_take_damage(
        &mut self,
        humanoid: Ref,
        amount: f32,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:GetState`.
    fn humanoid_get_state(&mut self, humanoid: Ref) -> u32;

    /// `Humanoid:GetStateEnabled`.
    fn humanoid_get_state_enabled(&mut self, humanoid: Ref, state: u32) -> bool;

    /// `Humanoid:GetMoveVelocity`.
    fn humanoid_get_move_velocity(&mut self, humanoid: Ref) -> Vector3;

    /// `Humanoid:GetRelativeVelocityAtFloor`.
    fn humanoid_get_relative_velocity_at_floor(&mut self, humanoid: Ref) -> Vector3;

    /// `Player:LoadCharacter` and `Player:LoadCharacterAsync`.
    fn player_load_character(&mut self, player: Ref)
    -> Result<Vec<SignalEmission>, CharacterError>;
}
