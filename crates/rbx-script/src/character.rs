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

use rbx_math::{Color3, Vector3};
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

    /// `Player:LoadCharacterWithHumanoidDescription` and its async spelling.
    ///
    /// The description is applied to the new character before it is parented
    /// at the spawn, then the ordinary load lifecycle runs.
    fn player_load_character_with_description(
        &mut self,
        player: Ref,
        fields: &DescriptionFields,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// Applies a description to an existing character.
    ///
    /// With `reset`, the rig's recorded original colours, sizes and
    /// attachments are restored before the description is applied.
    fn humanoid_apply_description(
        &mut self,
        humanoid: Ref,
        fields: &DescriptionFields,
        reset: bool,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// Creates a copy of the description last applied to `humanoid`.
    fn humanoid_applied_description(
        &mut self,
        humanoid: Ref,
    ) -> Result<Option<DescriptionFields>, CharacterError>;

    /// `Humanoid:AddAccessory`, including the attachment weld.
    fn humanoid_add_accessory(
        &mut self,
        humanoid: Ref,
        accessory: Ref,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:BuildRigFromAttachments`.
    fn humanoid_build_rig_from_attachments(
        &mut self,
        humanoid: Ref,
    ) -> Result<Vec<SignalEmission>, CharacterError>;

    /// `Humanoid:PlayEmote`. Returns whether the emote could be played.
    fn humanoid_play_emote(
        &mut self,
        humanoid: Ref,
        name: &str,
    ) -> Result<(bool, Vec<SignalEmission>), CharacterError>;

    /// `Players:GetHumanoidDescriptionFromUserId` and its async spelling.
    fn players_description_from_user_id(
        &mut self,
        user_id: i64,
    ) -> Result<Option<DescriptionFields>, CharacterError>;

    /// `Players:GetCharacterAppearanceInfoAsync`.
    fn players_appearance_info(
        &mut self,
        user_id: i64,
    ) -> Result<Option<AvatarInfoValue>, CharacterError>;

    /// `Players:CreateHumanoidModelFromDescription` and its async spelling.
    fn players_create_humanoid_model(
        &mut self,
        fields: &DescriptionFields,
        rig_type: u32,
    ) -> Result<Option<Ref>, CharacterError>;

    /// `Players:CreateHumanoidModelFromUserId` and its async spelling.
    ///
    /// The avatar's own `playerAvatarType` selects the rig.
    fn players_create_humanoid_model_from_user_id(
        &mut self,
        user_id: i64,
    ) -> Result<Option<Ref>, CharacterError>;
}

/// Every stored field of a `HumanoidDescription`, independent of the tree.
///
/// The field set and the meaning of each entry follow
/// `docs/spec/humanoid-character.md` section 3.9. Body-part and clothing IDs
/// are opaque asset IDs; the engine stores them and may resolve them through
/// `rbx-assets` when the content backend is available.
#[derive(Debug, Clone, PartialEq)]
pub struct DescriptionFields {
    /// `BodyTypeScale`, `DepthScale`, `HeightScale`, `ProportionScale`,
    /// `WidthScale`, `HeadScale`, in that order.
    pub scales: [f32; 6],
    /// `Head`, `Torso`, `LeftArm`, `RightArm`, `LeftLeg`, `RightLeg` IDs.
    pub body_parts: [i64; 6],
    /// `HeadColor`, `TorsoColor`, `LeftArmColor`, `RightArmColor`,
    /// `LeftLegColor`, `RightLegColor`.
    pub colors: [Color3; 6],
    /// `Face` asset ID.
    pub face: i64,
    /// `Shirt`, `Pants`, `GraphicTShirt` IDs.
    pub clothing: [i64; 3],
    /// `HairAccessory`, `HatAccessory`, `BackAccessory`, `FrontAccessory`,
    /// `WaistAccessory`, `NeckAccessory`, `ShouldersAccessory`,
    /// `FaceAccessory`, each a comma-separated decimal ID list.
    pub accessories: [String; 8],
    /// `WalkAnimation`, `RunAnimation`, `JumpAnimation`, `FallAnimation`,
    /// `ClimbAnimation`, `IdleAnimation`, `SwimAnimation`, `MoodAnimation`.
    pub animations: [i64; 8],
    /// `EmotesDataInternal`.
    pub emotes: String,
    /// `EquippedEmotesDataInternal`.
    pub equipped_emotes: String,
    /// `AccessoryBlob`.
    pub accessory_blob: String,
    /// `StaticFacialAnimation`.
    pub static_facial_animation: bool,
    /// `UseAvatarSettings`.
    pub use_avatar_settings: bool,
}

impl Default for DescriptionFields {
    /// The reflected new-instance defaults: the `Default` rig scale table and
    /// black body colours, with every asset ID zero or empty.
    fn default() -> Self {
        Self {
            scales: [0.3, 1.0, 1.0, 1.0, 1.0, 1.0],
            body_parts: [0; 6],
            colors: [Color3::new(0.0, 0.0, 0.0); 6],
            face: 0,
            clothing: [0; 3],
            accessories: std::array::from_fn(|_| String::new()),
            animations: [0; 8],
            emotes: String::new(),
            equipped_emotes: String::new(),
            accessory_blob: String::new(),
            static_facial_animation: false,
            use_avatar_settings: false,
        }
    }
}

/// One script-visible dictionary value.
///
/// The avatar appearance document is a nested table of strings, numbers,
/// booleans and arrays; this representation keeps the exact shape without
/// pulling a serialization dependency into the script host.
#[derive(Debug, Clone, PartialEq)]
pub enum AvatarInfoValue {
    /// A string value.
    String(String),
    /// A boolean value.
    Bool(bool),
    /// A number with no fractional part.
    Int(i64),
    /// A floating-point number.
    Float(f64),
    /// An ordered array.
    Array(Vec<AvatarInfoValue>),
    /// A keyed table with stable key order.
    Table(Vec<(String, AvatarInfoValue)>),
}
