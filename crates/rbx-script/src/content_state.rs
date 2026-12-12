//! Per-instance state for the runtime-content script classes.
//!
//! The classes in [`crate::content_api`] and the deprecated `Camera` helpers
//! have reflected properties but no place in the instance tree for the data
//! their methods exchange: joint label bindings, T-pose adjustments, finger
//! controls, feature-search parameter tables and camera roll. The host keeps
//! that data here, keyed by instance, so it is dropped with the context.

use std::collections::HashMap;

use mlua::Table;
use rbx_math::{CFrame, Vector3};
use rbx_variant::{Ref, Variant};

/// State of one camera whose helpers were used.
#[derive(Debug, Clone, Default)]
pub(crate) struct CameraState {
    /// Roll in radians applied by `Camera:SetRoll`, not baked into `CFrame`.
    pub(crate) roll: f32,
    /// The `SetCameraPanMode` selection; it has no getter.
    pub(crate) pan_mode: u32,
    /// A running `Camera:Interpolate` tween.
    pub(crate) interpolation: Option<CameraInterpolation>,
}

/// One linear `Camera:Interpolate` tween.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CameraInterpolation {
    /// `CFrame` at the call.
    pub(crate) start_cframe: CFrame,
    /// `CFrame` at the end of the tween.
    pub(crate) end_cframe: CFrame,
    /// `Focus` at the call.
    pub(crate) start_focus: CFrame,
    /// `Focus` at the end of the tween.
    pub(crate) end_focus: CFrame,
    /// Elapsed seconds.
    pub(crate) elapsed: f64,
    /// Total duration in seconds.
    pub(crate) duration: f64,
}

/// The `FeatureSearchParams` tables of one object.
pub(crate) struct FeatureSearchState {
    /// Channel weights, a string-keyed dictionary.
    pub(crate) channel_weights: Table,
    /// Per-row cost biases.
    pub(crate) cost_biases: Table,
    /// Filters, a string-keyed dictionary.
    pub(crate) filters: Table,
    /// Requested result fields.
    pub(crate) returned_fields: Table,
}

/// Every per-instance state map of the content classes.
#[derive(Default)]
pub(crate) struct ContentStates {
    /// Joint labels bound by `HumanoidRigDescription:SetJoint` and
    /// `DigitsRigDescription:SetJoint`.
    pub(crate) rig_joints: HashMap<(Ref, u32), Option<Ref>>,
    /// T-pose adjustments bound by `SetTposeAdjustment`.
    pub(crate) rig_tpose: HashMap<(Ref, u32), CFrame>,
    /// Finger controls set through `DigitsRigDescription:SetFingerControl`.
    pub(crate) digits: HashMap<(Ref, u32), Vector3>,
    /// Finger targets set through `DigitsRigDescription:SetFingerTip`.
    pub(crate) finger_tips: HashMap<(Ref, u32), Vector3>,
    /// Ordered input pins of an `AnimationNodeDefinition`.
    pub(crate) node_pins: HashMap<Ref, Vec<String>>,
    /// Parameters set through `AnimationPlayer:SetParameter`.
    pub(crate) animation_player: HashMap<Ref, HashMap<String, Variant>>,
    /// `HapticEffect:SetWaveformKeys` waveforms: `(time_ms, value,
    /// interpolation)` in ascending time order.
    pub(crate) haptic_waveforms: HashMap<Ref, Vec<(f64, f64, u32)>>,
    /// The last `HapticService:SetMotor` intensity per `(UserInputType,
    /// VibrationMotor)`.
    pub(crate) haptic_motors: HashMap<(u32, u32), f32>,
    /// Camera helper state.
    pub(crate) cameras: HashMap<Ref, CameraState>,
    /// Feature-search parameter tables.
    pub(crate) feature_search: HashMap<Ref, FeatureSearchState>,
}

impl ContentStates {
    /// The camera state, creating a default for a camera that has none.
    pub(crate) fn camera(&mut self, camera: Ref) -> &mut CameraState {
        self.cameras.entry(camera).or_default()
    }

    /// Forgets every map entry owned by a destroyed instance.
    pub(crate) fn forget(&mut self, instance: Ref) {
        self.rig_joints.retain(|(owner, _), _| *owner != instance);
        self.rig_tpose.retain(|(owner, _), _| *owner != instance);
        self.digits.retain(|(owner, _), _| *owner != instance);
        self.finger_tips.retain(|(owner, _), _| *owner != instance);
        self.node_pins.remove(&instance);
        self.animation_player.remove(&instance);
        self.haptic_waveforms.remove(&instance);
        self.cameras.remove(&instance);
        self.feature_search.remove(&instance);
    }
}
