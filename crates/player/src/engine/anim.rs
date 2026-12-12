//! Engine wiring for `rbx-anim`: tween channels over the DOM and skeletal
//! animation over a rig of parts and `Motor6D`s.
//!
//! Tweens advance once per frame with `frameDelta` at the start of
//! `Heartbeat`; animation tracks advance with `simDelta` in the animation row,
//! and the pending joint transforms are applied after `PreSimulation`, before
//! the physics worldsteps. See `docs/spec/tween-animation.md` section 10.
//!
//! Every provider method returns its property writes instead of applying them,
//! so the script host can drop the provider borrow before a `Changed` handler
//! runs.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use rbx_anim::{
    AnimError as CoreAnimError, AnimationEvent as CoreAnimationEvent, AnimationPriority, Animator,
    ChannelSpec, EasingDirection, EasingStyle, Keyframe, KeyframeMarker, KeyframeSequence, Motor6D,
    PlaybackState as CorePlaybackState, Pose, PoseEasingDirection, PoseEasingStyle, PropertyKind,
    PropertySource, PropertyValue, Rig, RigPart, TargetId, TrackId, TrackState, TweenError,
    TweenEvent as CoreTweenEvent, TweenId, TweenInfo, TweenService, TweenValue,
};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, Rect, UDim, UDim2, Vector2, Vector2int16, Vector3};
use rbx_reflection::PropertyTag;
use rbx_script::{
    AnimError, AnimProvider, AnimWrite, AnimationAdvance, AnimationEvent, PlaybackState,
    ScriptMetadata, TrackHandle, TrackInfo, TweenAdvance, TweenEvent, TweenHandle, TweenInfoSpec,
};
use rbx_variant::{EnumValue, Ref, Variant, VariantType};

/// Installs an animation provider over `dom` and returns it as the host-facing
/// trait object.
pub(crate) fn install(
    dom: Rc<Dom>,
    metadata: Rc<dyn ScriptMetadata>,
    content: Option<crate::engine::SharedContentHost>,
) -> Rc<RefCell<dyn AnimProvider>> {
    Rc::new(RefCell::new(AnimEngine::new(dom, metadata, content)))
}

/// One animator instance and its tracks.
struct AnimatorState {
    instance: Instance,
    animator: Animator,
    handles: HashMap<TrackId, u64>,
}

/// One track created by `LoadAnimation`.
struct TrackRecord {
    animator: Ref,
    track: TrackId,
    animation: Ref,
}

/// One `Motor6D` joint with its instance identity.
struct JointRef {
    motor: Instance,
    part1: Option<Instance>,
    c0: CFrame,
    c1: CFrame,
}

/// A rig snapshot used for one evaluation or application pass.
struct RigSnapshot {
    rig: Rig,
    joints: Vec<JointRef>,
    parts: Vec<(String, CFrame)>,
}

/// The tween and animation provider over one instance tree.
struct AnimEngine {
    dom: Rc<Dom>,
    metadata: Rc<dyn ScriptMetadata>,
    content: Option<crate::engine::SharedContentHost>,
    tweens: TweenService,
    animators: BTreeMap<u64, AnimatorState>,
    tracks: HashMap<u64, TrackRecord>,
    next_track: u64,
    pending: Vec<(u64, BTreeMap<String, CFrame>)>,
}

impl AnimEngine {
    fn new(
        dom: Rc<Dom>,
        metadata: Rc<dyn ScriptMetadata>,
        content: Option<crate::engine::SharedContentHost>,
    ) -> Self {
        Self {
            dom,
            metadata,
            content,
            tweens: TweenService::new(),
            animators: BTreeMap::new(),
            tracks: HashMap::new(),
            next_track: 0,
            pending: Vec::new(),
        }
    }

    fn instance(&self, referent: Ref) -> Option<Instance> {
        self.dom.instance(referent)
    }
}

impl AnimProvider for AnimEngine {
    fn create_tween(
        &mut self,
        target: Ref,
        info: &TweenInfoSpec,
        goals: &[(String, Variant)],
    ) -> Result<TweenHandle, AnimError> {
        let instance = self
            .instance(target)
            .ok_or_else(|| AnimError::InvalidArgument("the tween target does not exist".into()))?;
        let class = instance.class_name();
        let mut channels = Vec::with_capacity(goals.len());
        {
            let registry = self.metadata.property_registry().ok_or_else(|| {
                AnimError::InvalidArgument("property metadata is unavailable".into())
            })?;
            for (name, goal) in goals {
                let descriptor =
                    registry
                        .property(class, name)
                        .ok_or_else(|| AnimError::UnknownProperty {
                            class: class.to_owned(),
                            property: name.clone(),
                        })?;
                if descriptor.has_tag(PropertyTag::ReadOnly)
                    || descriptor.has_tag(PropertyTag::NotScriptable)
                    || descriptor.has_tag(PropertyTag::WriteOnly)
                {
                    return Err(AnimError::InvalidArgument(format!(
                        "property {name} cannot be written by a script"
                    )));
                }
                let expected = match &descriptor.value_type {
                    rbx_reflection::PropertyValueType::Variant(ty) => *ty,
                    rbx_reflection::PropertyValueType::Unsupported(unsupported) => {
                        return Err(AnimError::UnsupportedType {
                            property: name.clone(),
                            value_type: format!("{}.{}", unsupported.category, unsupported.name),
                        });
                    }
                };
                if goal.ty() != expected {
                    return Err(AnimError::TypeMismatch {
                        property: name.clone(),
                        expected: format!("{expected:?}"),
                        given: format!("{:?}", goal.ty()),
                    });
                }
                let kind = property_kind(expected).ok_or_else(|| AnimError::UnsupportedType {
                    property: name.clone(),
                    value_type: format!("{expected:?}"),
                })?;
                if !kind.is_tweenable() {
                    return Err(AnimError::UnsupportedType {
                        property: name.clone(),
                        value_type: format!("{expected:?}"),
                    });
                }
                let value = goal_value(goal, descriptor.enum_name.as_deref())?;
                let channel = ChannelSpec::new(name.clone(), kind, value).map_err(tween_error)?;
                channels.push(channel);
            }
        }
        let info = core_info(info)?;
        let id = self.tweens.create(TargetId(target.get()), info, channels);
        Ok(TweenHandle(id.0))
    }

    fn play_tween(&mut self, tween: TweenHandle) -> Result<Vec<TweenEvent>, AnimError> {
        let mut source = DomProperties::new(&self.dom, &self.metadata);
        let events = self
            .tweens
            .play(TweenId(tween.0), &mut source)
            .map_err(tween_error)?;
        Ok(events.into_iter().map(tween_event).collect())
    }

    fn pause_tween(&mut self, tween: TweenHandle) -> Result<(), AnimError> {
        self.tweens.pause(TweenId(tween.0)).map_err(tween_error)
    }

    fn cancel_tween(&mut self, tween: TweenHandle) -> Result<Vec<TweenEvent>, AnimError> {
        let events = self.tweens.cancel(TweenId(tween.0)).map_err(tween_error)?;
        Ok(events.into_iter().map(tween_event).collect())
    }

    fn tween_state(&mut self, tween: TweenHandle) -> Option<PlaybackState> {
        self.tweens
            .playback_state(TweenId(tween.0))
            .map(playback_state)
    }

    fn get_value(
        &mut self,
        alpha: f32,
        easing_style: u32,
        easing_direction: u32,
    ) -> Result<f32, AnimError> {
        let style = EasingStyle::from_value(easing_style as i32)
            .ok_or_else(|| AnimError::InvalidArgument("unknown EasingStyle".into()))?;
        let direction = EasingDirection::from_value(easing_direction as i32)
            .ok_or_else(|| AnimError::InvalidArgument("unknown EasingDirection".into()))?;
        rbx_anim::get_value(alpha, style, direction)
            .map_err(|error| AnimError::InvalidArgument(error.to_string()))
    }

    fn advance_tweens(&mut self, frame_delta: f64) -> TweenAdvance {
        let mut source = DomProperties::new(&self.dom, &self.metadata);
        let advance = self.tweens.advance(frame_delta as f32, &mut source);
        TweenAdvance {
            events: advance.events.into_iter().map(tween_event).collect(),
            writes: source.writes,
        }
    }

    fn load_animation(&mut self, animator: Ref, animation: Ref) -> Result<TrackHandle, AnimError> {
        let animator_instance = self
            .instance(animator)
            .ok_or_else(|| AnimError::InvalidArgument("the Animator does not exist".into()))?;
        if !has_ancestor_class(&animator_instance, "Workspace") {
            return Err(AnimError::NotInWorkspace);
        }
        let animation_instance = self
            .instance(animation)
            .ok_or_else(|| AnimError::InvalidArgument("the Animation does not exist".into()))?;
        if !animation_instance.is_a("Animation") {
            return Err(AnimError::InvalidArgument(
                "LoadAnimation expects an Animation instance".into(),
            ));
        }
        let sequence_instance = match animation_instance
            .children()
            .into_iter()
            .find(|child| child.is_a("KeyframeSequence"))
        {
            Some(sequence) => sequence,
            None => resolved_sequence(&self.dom, self.content.as_ref(), &animation_instance)?,
        };
        let sequence = sequence_from_instance(&sequence_instance)?;
        let animation_id =
            effective_content_string(&animation_instance, &["AnimationContent", "AnimationId"]);
        let key = animator.get();
        let state = self.animators.entry(key).or_insert_with(|| AnimatorState {
            instance: animator_instance,
            animator: Animator::new(),
            handles: HashMap::new(),
        });
        let track = state
            .animator
            .load_animation(animation_id, &sequence)
            .map_err(core_error)?;
        let handle = self.next_track;
        self.next_track += 1;
        state.handles.insert(track, handle);
        self.tracks.insert(
            handle,
            TrackRecord {
                animator,
                track,
                animation,
            },
        );
        Ok(TrackHandle(handle))
    }

    fn track_info(&mut self, track: TrackHandle) -> Option<TrackInfo> {
        let record = self.tracks.get(&track.0)?;
        let state = self.animators.get(&record.animator.get())?;
        let animation = state.animator.track(record.track)?;
        Some(TrackInfo {
            animator: record.animator,
            animation: record.animation,
            length: animation.length(),
            looped: animation.looped(),
            priority: animation.priority().value() as u32,
            speed: animation.speed(),
            time_position: animation.time_position(),
            is_playing: animation.is_playing(),
            weight_current: animation.weight_current(),
            weight_target: animation.weight_target(),
        })
    }

    fn play_track(
        &mut self,
        track: TrackHandle,
        fade_time: f64,
        weight: f32,
        speed: f32,
    ) -> Result<Vec<AnimationEvent>, AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        let events = state
            .animator
            .play(track_id, fade_time as f32, weight, speed)
            .map_err(core_error)?;
        Ok(events
            .into_iter()
            .filter_map(|event| animation_event(state, event))
            .collect())
    }

    fn stop_track(
        &mut self,
        track: TrackHandle,
        fade_time: f64,
    ) -> Result<Vec<AnimationEvent>, AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        let events = state
            .animator
            .stop(track_id, fade_time as f32)
            .map_err(core_error)?;
        Ok(events
            .into_iter()
            .filter_map(|event| animation_event(state, event))
            .collect())
    }

    fn adjust_track_speed(&mut self, track: TrackHandle, speed: f32) -> Result<(), AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        state
            .animator
            .adjust_speed(track_id, speed)
            .map_err(core_error)
    }

    fn adjust_track_weight(
        &mut self,
        track: TrackHandle,
        weight: f32,
        fade_time: f64,
    ) -> Result<(), AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        state
            .animator
            .adjust_weight(track_id, weight, fade_time as f32)
            .map_err(core_error)
    }

    fn set_track_time(&mut self, track: TrackHandle, time: f32) -> Result<(), AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        state
            .animator
            .set_time_position(track_id, time)
            .map_err(core_error)
    }

    fn set_track_looped(&mut self, track: TrackHandle, looped: bool) -> Result<(), AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        state
            .animator
            .track_mut(track_id)
            .ok_or_else(|| unknown_track(track))?
            .set_looped(looped);
        Ok(())
    }

    fn set_track_priority(&mut self, track: TrackHandle, priority: u32) -> Result<(), AnimError> {
        let priority = AnimationPriority::from_value(priority as i32)
            .ok_or_else(|| AnimError::InvalidArgument("unknown AnimationPriority".into()))?;
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        state
            .animator
            .track_mut(track_id)
            .ok_or_else(|| unknown_track(track))?
            .set_priority(priority);
        Ok(())
    }

    fn track_marker_time(&mut self, track: TrackHandle, name: &str) -> Result<f32, AnimError> {
        let (key, track_id) = self.track_key(track)?;
        let state = self
            .animators
            .get_mut(&key)
            .ok_or_else(|| unknown_track(track))?;
        state
            .animator
            .track(track_id)
            .ok_or_else(|| unknown_track(track))?
            .time_of_keyframe(name)
            .map_err(core_error)
    }

    fn playing_tracks(&mut self, animator: Ref) -> Vec<TrackHandle> {
        let Some(state) = self.animators.get(&animator.get()) else {
            return Vec::new();
        };
        state
            .animator
            .get_playing_animation_tracks()
            .into_iter()
            .filter_map(|track| state.handles.get(&track).copied())
            .map(TrackHandle)
            .collect()
    }

    fn advance_animations(&mut self, sim_delta: f64) -> AnimationAdvance {
        let mut events = Vec::new();
        let mut writes = Vec::new();
        let mut pending = Vec::new();
        let dom = &self.dom;
        for (key, state) in &mut self.animators {
            let active =
                state.animator.tracks().iter().any(|track| {
                    matches!(track.state(), TrackState::Playing | TrackState::Stopping)
                });
            if !active {
                pending.push((*key, BTreeMap::new()));
                continue;
            }
            let snapshot = rig_snapshot(dom, &state.instance);
            let step = state.animator.advance(sim_delta as f32, &snapshot.rig);
            for (joint, joint_ref) in snapshot.rig.joints().iter().zip(&snapshot.joints) {
                let (Some(part1), true) = (&joint.part1, joint.enabled) else {
                    continue;
                };
                let Some(transform) = step.transforms.get(part1) else {
                    continue;
                };
                writes.push(AnimWrite::new(
                    joint_ref.motor.referent(),
                    "Transform",
                    Variant::CFrame(*transform),
                ));
            }
            for event in step.events {
                if let Some(event) = animation_event(state, event) {
                    events.push(event);
                }
            }
            pending.push((*key, step.transforms));
        }
        self.pending = pending;
        AnimationAdvance { events, writes }
    }

    fn apply_animation_transforms(&mut self) -> Vec<AnimWrite> {
        let pending = std::mem::take(&mut self.pending);
        let mut writes = Vec::new();
        for (key, transforms) in pending {
            let Some(state) = self.animators.get(&key) else {
                continue;
            };
            let snapshot = rig_snapshot(&self.dom, &state.instance);
            let mut overlay: BTreeMap<String, CFrame> = snapshot.parts.iter().cloned().collect();
            for (joint, joint_ref) in snapshot.rig.joints().iter().zip(&snapshot.joints) {
                let (Some(part0), Some(part1)) = (&joint.part0, &joint.part1) else {
                    continue;
                };
                let Some(transform) = transforms.get(part1) else {
                    continue;
                };
                let Some(part0_frame) = overlay.get(part0).copied() else {
                    continue;
                };
                let Some(part1_instance) = &joint_ref.part1 else {
                    continue;
                };
                let value = part0_frame * joint_ref.c0 * *transform * joint_ref.c1.inverse();
                writes.push(AnimWrite::new(
                    part1_instance.referent(),
                    "CFrame",
                    Variant::CFrame(value),
                ));
                overlay.insert(part1.clone(), value);
            }
        }
        writes
    }
}

impl AnimEngine {
    /// The animator key and provider track id for a handle.
    fn track_key(&self, track: TrackHandle) -> Result<(u64, TrackId), AnimError> {
        let record = self
            .tracks
            .get(&track.0)
            .ok_or_else(|| unknown_track(track))?;
        Ok((record.animator.get(), record.track))
    }
}

/// Reads and writes properties through the tree, collecting every write for
/// the host to apply after the provider borrow is dropped.
struct DomProperties<'a> {
    dom: &'a Rc<Dom>,
    metadata: &'a Rc<dyn ScriptMetadata>,
    writes: Vec<AnimWrite>,
}

impl<'a> DomProperties<'a> {
    fn new(dom: &'a Rc<Dom>, metadata: &'a Rc<dyn ScriptMetadata>) -> Self {
        Self {
            dom,
            metadata,
            writes: Vec::new(),
        }
    }
}

impl PropertySource for DomProperties<'_> {
    fn read(&self, target: TargetId, property: &str) -> Option<PropertyValue> {
        let referent = Ref::new(target.0)?;
        let instance = self.dom.instance(referent)?;
        let class = instance.class_name();
        let value_type = self.metadata.property_type(class, property);
        let enumeration = self.metadata.property_enum(class, property);
        let variant = rbx_script::transform_property(self.metadata.as_ref(), &instance, property)
            .or_else(|| instance.get_property(property))
            .or_else(|| self.metadata.default_property(class, property))
            .or_else(|| value_type.and_then(default_variant))?;
        property_value(&variant, enumeration.as_deref())
    }

    fn write(&mut self, target: TargetId, property: &str, value: TweenValue) {
        let Some(referent) = Ref::new(target.0) else {
            return;
        };
        self.writes
            .push(AnimWrite::new(referent, property, tween_value(value)));
    }

    fn exists(&self, target: TargetId) -> bool {
        Ref::new(target.0).is_some_and(|referent| self.dom.instance(referent).is_some())
    }
}

fn unknown_track(track: TrackHandle) -> AnimError {
    AnimError::UnknownTrack(track.0)
}

fn tween_event(event: CoreTweenEvent) -> TweenEvent {
    TweenEvent {
        tween: TweenHandle(event.tween.0),
        state: playback_state(event.state),
    }
}

fn playback_state(state: CorePlaybackState) -> PlaybackState {
    match state {
        CorePlaybackState::Begin => PlaybackState::Begin,
        CorePlaybackState::Delayed => PlaybackState::Delayed,
        CorePlaybackState::Playing => PlaybackState::Playing,
        CorePlaybackState::Paused => PlaybackState::Paused,
        CorePlaybackState::Completed => PlaybackState::Completed,
        CorePlaybackState::Cancelled => PlaybackState::Cancelled,
    }
}

fn animation_event(state: &AnimatorState, event: CoreAnimationEvent) -> Option<AnimationEvent> {
    let handle = |track: TrackId| state.handles.get(&track).copied().map(TrackHandle);
    Some(match event {
        CoreAnimationEvent::AnimationPlayed { track } => AnimationEvent::AnimationPlayed {
            track: handle(track)?,
        },
        CoreAnimationEvent::KeyframeReached { track, name } => AnimationEvent::KeyframeReached {
            track: handle(track)?,
            name,
        },
        CoreAnimationEvent::MarkerReached {
            track,
            marker,
            value,
        } => AnimationEvent::MarkerReached {
            track: handle(track)?,
            marker,
            value,
        },
        CoreAnimationEvent::DidLoop { track } => AnimationEvent::DidLoop {
            track: handle(track)?,
        },
        CoreAnimationEvent::Stopped { track } => AnimationEvent::Stopped {
            track: handle(track)?,
        },
        CoreAnimationEvent::Ended { track } => AnimationEvent::Ended {
            track: handle(track)?,
        },
    })
}

fn core_error(error: CoreAnimError) -> AnimError {
    match error {
        CoreAnimError::InvalidAnimationData(error) => {
            AnimError::InvalidAnimationData(error.to_string())
        }
        CoreAnimError::UnknownTrack(_) => {
            AnimError::InvalidArgument("unknown animation track".into())
        }
        CoreAnimError::UnknownKeyframe(name) => AnimError::UnknownKeyframe(name),
    }
}

fn tween_error(error: TweenError) -> AnimError {
    match error {
        TweenError::UnsupportedType(kind) => AnimError::UnsupportedType {
            property: String::new(),
            value_type: format!("{kind:?}"),
        },
        TweenError::TypeMismatch { expected, given } => AnimError::TypeMismatch {
            property: String::new(),
            expected: format!("{expected:?}"),
            given: format!("{given:?}"),
        },
        TweenError::MissingProperty(property) => {
            AnimError::InvalidArgument(format!("property {property} cannot be read"))
        }
        TweenError::UnknownTween(id) => AnimError::UnknownTween(id),
    }
}

fn core_info(info: &TweenInfoSpec) -> Result<TweenInfo, AnimError> {
    let style = EasingStyle::from_value(info.easing_style as i32)
        .ok_or_else(|| AnimError::InvalidArgument("unknown EasingStyle".into()))?;
    let direction = EasingDirection::from_value(info.easing_direction as i32)
        .ok_or_else(|| AnimError::InvalidArgument("unknown EasingDirection".into()))?;
    TweenInfo::from_parts(
        info.time as f32,
        style,
        direction,
        f64::from(info.repeat_count),
        info.reverses,
        info.delay_time as f32,
    )
    .map_err(|error| AnimError::InvalidArgument(error.to_string()))
}

fn property_kind(ty: VariantType) -> Option<PropertyKind> {
    Some(match ty {
        VariantType::Float32 | VariantType::Float64 => PropertyKind::Number,
        VariantType::Bool => PropertyKind::Boolean,
        VariantType::Vector2 => PropertyKind::Vector2,
        VariantType::Vector3 => PropertyKind::Vector3,
        VariantType::Vector2int16 => PropertyKind::Vector2int16,
        VariantType::CFrame => PropertyKind::CFrame,
        VariantType::Color3 => PropertyKind::Color3,
        VariantType::UDim => PropertyKind::UDim,
        VariantType::UDim2 => PropertyKind::UDim2,
        VariantType::Rect => PropertyKind::Rect,
        VariantType::Enum => PropertyKind::EnumItem,
        VariantType::Int32 => PropertyKind::Int32,
        VariantType::String => PropertyKind::String,
        VariantType::BrickColor => PropertyKind::BrickColor,
        VariantType::NumberSequence => PropertyKind::NumberSequence,
        VariantType::ColorSequence => PropertyKind::ColorSequence,
        VariantType::NumberRange => PropertyKind::NumberRange,
        VariantType::Vector3int16 => PropertyKind::Vector3int16,
        VariantType::Ray => PropertyKind::Ray,
        VariantType::ContentId => PropertyKind::ContentId,
        VariantType::Ref => PropertyKind::InstanceRef,
        _ => return None,
    })
}

fn goal_value(value: &Variant, enumeration: Option<&str>) -> Result<PropertyValue, AnimError> {
    property_value(value, enumeration).ok_or_else(|| AnimError::UnsupportedType {
        property: String::new(),
        value_type: format!("{:?}", value.ty()),
    })
}

fn property_value(value: &Variant, enumeration: Option<&str>) -> Option<PropertyValue> {
    Some(match value {
        Variant::Float32(value) => PropertyValue::Number(*value),
        Variant::Float64(value) => PropertyValue::Number(*value as f32),
        Variant::Bool(value) => PropertyValue::Boolean(*value),
        Variant::Vector2(value) => PropertyValue::Vector2(*value),
        Variant::Vector3(value) => PropertyValue::Vector3(*value),
        Variant::Vector2int16(value) => PropertyValue::Vector2int16(*value),
        Variant::CFrame(value) => PropertyValue::CFrame(*value),
        Variant::Color3(value) => PropertyValue::Color3(*value),
        Variant::UDim(value) => PropertyValue::UDim(*value),
        Variant::UDim2(value) => PropertyValue::UDim2(*value),
        Variant::Rect(value) => PropertyValue::Rect(*value),
        Variant::Enum(EnumValue(value)) => PropertyValue::EnumItem(rbx_anim::EnumItem {
            enumeration: enumeration.unwrap_or_default().to_owned(),
            value: *value as i32,
        }),
        Variant::Int32(value) => PropertyValue::Int32(*value),
        Variant::String(value) => PropertyValue::String(value.clone()),
        Variant::BrickColor(value) => PropertyValue::BrickColor(*value),
        Variant::NumberSequence(value) => PropertyValue::NumberSequence(value.clone()),
        Variant::ColorSequence(value) => PropertyValue::ColorSequence(value.clone()),
        Variant::NumberRange(value) => PropertyValue::NumberRange(*value),
        Variant::Vector3int16(value) => PropertyValue::Vector3int16(*value),
        Variant::Ray(value) => PropertyValue::Ray(*value),
        Variant::ContentId(value) => PropertyValue::ContentId(value.0.clone()),
        Variant::Ref(value) => PropertyValue::InstanceRef(value.map_or(0, Ref::get)),
        _ => return None,
    })
}

fn tween_value(value: TweenValue) -> Variant {
    match value {
        TweenValue::Number(value) => Variant::Float32(value),
        TweenValue::Boolean(value) => Variant::Bool(value),
        TweenValue::Vector2(value) => Variant::Vector2(value),
        TweenValue::Vector3(value) => Variant::Vector3(value),
        TweenValue::Vector2int16(value) => Variant::Vector2int16(value),
        TweenValue::CFrame(value) => Variant::CFrame(value),
        TweenValue::Color3(value) => Variant::Color3(value),
        TweenValue::UDim(value) => Variant::UDim(value),
        TweenValue::UDim2(value) => Variant::UDim2(value),
        TweenValue::Rect(value) => Variant::Rect(value),
        TweenValue::EnumItem(value) => Variant::Enum(EnumValue(value.value.max(0) as u32)),
    }
}

fn default_variant(ty: VariantType) -> Option<Variant> {
    Some(match ty {
        VariantType::Float32 => Variant::Float32(0.0),
        VariantType::Float64 => Variant::Float64(0.0),
        VariantType::Bool => Variant::Bool(false),
        VariantType::Vector2 => Variant::Vector2(Vector2::ZERO),
        VariantType::Vector3 => Variant::Vector3(Vector3::ZERO),
        VariantType::Vector2int16 => Variant::Vector2int16(Vector2int16::new(0, 0)),
        VariantType::CFrame => Variant::CFrame(CFrame::IDENTITY),
        VariantType::Color3 => Variant::Color3(Color3::new(0.0, 0.0, 0.0)),
        VariantType::UDim => Variant::UDim(UDim::new(0.0, 0.0)),
        VariantType::UDim2 => Variant::UDim2(UDim2::new(0.0, 0.0, 0.0, 0.0)),
        VariantType::Rect => Variant::Rect(Rect::new(Vector2::ZERO, Vector2::ZERO)),
        VariantType::Enum => Variant::Enum(EnumValue(0)),
        VariantType::Int32 => Variant::Int32(0),
        VariantType::String => Variant::String(String::new()),
        VariantType::Vector3int16 => Variant::Vector3int16(rbx_math::Vector3int16::new(0, 0, 0)),
        _ => return None,
    })
}

fn has_ancestor_class(instance: &Instance, class: &str) -> bool {
    if instance.is_a(class) {
        return true;
    }
    let mut current = instance.parent();
    while let Some(node) = current {
        if node.is_a(class) {
            return true;
        }
        current = node.parent();
    }
    false
}

/// The first non-empty `Content`/`ContentId` alias of `properties`.
fn effective_content_string(instance: &Instance, properties: &[&str]) -> String {
    for property in properties {
        let value = content_string(instance, property);
        if !value.is_empty() {
            return value;
        }
    }
    String::new()
}

/// Resolves an `AnimationId` through the local store and returns the first
/// `KeyframeSequence` in document order.
fn resolved_sequence(
    dom: &Dom,
    content: Option<&crate::engine::SharedContentHost>,
    animation: &Instance,
) -> Result<Instance, AnimError> {
    let Some(content) = content else {
        return Err(AnimError::AnimationNotResolved);
    };
    let reference = effective_content_string(animation, &["AnimationContent", "AnimationId"]);
    if reference.is_empty() {
        return Err(AnimError::AnimationNotResolved);
    }
    let reference = legacy_asset_reference(&reference);
    let mut content = content.borrow_mut();
    let container = content
        .animation_container(&reference)
        .map_err(|_| AnimError::AnimationNotResolved)?;
    let tree = crate::engine::assets::container_tree(&container)
        .map_err(|_| AnimError::AnimationNotResolved)?;
    let anchor = dom
        .new_instance("Folder")
        .map_err(|_| AnimError::AnimationNotResolved)?;
    rbx_formats::dom::tree_to_dom(&tree, dom, Some(&anchor));
    let roots = anchor.children();
    let mut stack: Vec<Instance> = roots.into_iter().rev().collect();
    let mut found = None;
    while let Some(instance) = stack.pop() {
        if instance.is_a("KeyframeSequence") {
            found = Some(instance);
            break;
        }
        for child in instance.children().into_iter().rev() {
            stack.push(child);
        }
    }
    let Some(sequence) = found else {
        return Err(AnimError::AnimationNotResolved);
    };
    sequence
        .set_parent(None)
        .map_err(|_| AnimError::AnimationNotResolved)?;
    Ok(sequence)
}

/// Rewrites the legacy `http://www.roblox.com/asset/?id=N` form to
/// `rbxassetid://N`.
///
/// The default avatar animation values use that form. Asset delivery keys
/// model and animation content by id, and the legacy URL is the same asset.
fn legacy_asset_reference(reference: &str) -> String {
    for prefix in [
        "http://www.roblox.com/asset/?id=",
        "https://www.roblox.com/asset/?id=",
        "http://roblox.com/asset/?id=",
        "https://roblox.com/asset/?id=",
    ] {
        if let Some(id) = reference.strip_prefix(prefix) {
            let id = id.split('&').next().unwrap_or(id);
            if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) {
                return format!("rbxassetid://{id}");
            }
        }
    }
    reference.to_owned()
}

fn content_string(instance: &Instance, property: &str) -> String {
    match instance.get_property(property) {
        Some(Variant::ContentId(value)) => value.0,
        Some(Variant::String(value)) => value,
        Some(Variant::Content(rbx_variant::Content::Uri(value))) => value,
        _ => String::new(),
    }
}

fn bool_property(instance: &Instance, property: &str, default: bool) -> bool {
    match instance.get_property(property) {
        Some(Variant::Bool(value)) => value,
        _ => default,
    }
}

fn number_property(instance: &Instance, property: &str, default: f32) -> f32 {
    match instance.get_property(property) {
        Some(Variant::Float32(value)) => value,
        Some(Variant::Float64(value)) => value as f32,
        Some(Variant::Int32(value)) => value as f32,
        _ => default,
    }
}

fn enum_property(instance: &Instance, property: &str, default: u32) -> u32 {
    match instance.get_property(property) {
        Some(Variant::Enum(EnumValue(value))) => value,
        Some(Variant::Int32(value)) if value >= 0 => value as u32,
        _ => default,
    }
}

fn cframe_property(instance: &Instance, property: &str) -> CFrame {
    match instance.get_property(property) {
        Some(Variant::CFrame(value)) => value,
        _ => CFrame::IDENTITY,
    }
}

fn ref_property(instance: &Instance, property: &str) -> Option<Ref> {
    match instance.get_property(property) {
        Some(Variant::Ref(referent)) => referent,
        _ => None,
    }
}

fn string_property(instance: &Instance, property: &str) -> String {
    match instance.get_property(property) {
        Some(Variant::String(value)) => value,
        Some(Variant::ContentId(value)) => value.0,
        Some(Variant::Content(rbx_variant::Content::Uri(value))) => value,
        _ => String::new(),
    }
}

fn sequence_from_instance(sequence: &Instance) -> Result<KeyframeSequence, AnimError> {
    let mut data = KeyframeSequence::new();
    data.set_looped(bool_property(sequence, "Loop", false));
    data.set_priority(
        AnimationPriority::from_value(enum_property(sequence, "Priority", 1000) as i32)
            .unwrap_or_default(),
    );
    for keyframe in sequence
        .children()
        .into_iter()
        .filter(|child| child.is_a("Keyframe"))
    {
        let time = number_property(&keyframe, "Time", 0.0);
        if !time.is_finite() {
            return Err(AnimError::InvalidAnimationData(
                "keyframe time must be finite".into(),
            ));
        }
        let mut entry = Keyframe::new(time.max(0.0), keyframe.name());
        for child in keyframe.children() {
            if child.is_a("Pose") {
                entry.add_pose(pose_from_instance(&child)?);
            } else if child.is_a("KeyframeMarker") {
                entry.add_marker(KeyframeMarker::new(
                    child.name(),
                    string_property(&child, "Value"),
                ));
            }
        }
        data.add_keyframe(entry);
    }
    Ok(data)
}

fn pose_from_instance(instance: &Instance) -> Result<Pose, AnimError> {
    let cframe = cframe_property(instance, "CFrame");
    if !cframe
        .get_components()
        .iter()
        .all(|value| value.is_finite())
    {
        return Err(AnimError::InvalidAnimationData(
            "pose transform must be finite".into(),
        ));
    }
    let style = PoseEasingStyle::from_value(enum_property(instance, "EasingStyle", 0) as i32)
        .unwrap_or(PoseEasingStyle::Linear);
    let direction =
        PoseEasingDirection::from_value(enum_property(instance, "EasingDirection", 0) as i32)
            .unwrap_or(PoseEasingDirection::In);
    let mut pose = Pose::new(instance.name(), cframe).with_easing(style, direction);
    for child in instance.children() {
        if child.is_a("Pose") {
            pose.add_sub_pose(pose_from_instance(&child)?);
        }
    }
    Ok(pose)
}

fn rig_snapshot(dom: &Rc<Dom>, animator: &Instance) -> RigSnapshot {
    let Some(root) = rig_root(animator) else {
        return RigSnapshot {
            rig: Rig::default(),
            joints: Vec::new(),
            parts: Vec::new(),
        };
    };
    let mut nodes = Vec::new();
    if root.is_a("BasePart") {
        nodes.push(root.clone());
    }
    nodes.extend(root.descendants());
    let mut parts = Vec::new();
    let mut part_names: BTreeMap<u64, String> = BTreeMap::new();
    for node in &nodes {
        if node.is_a("BasePart") {
            let name = node.name();
            let cframe = cframe_property(node, "CFrame");
            part_names.insert(node.referent().get(), name.clone());
            parts.push((name.clone(), cframe));
        }
    }
    let mut motors = Vec::new();
    let mut joints = Vec::new();
    for node in &nodes {
        if !node.is_a("Motor6D") {
            continue;
        }
        let part0_ref = ref_property(node, "Part0");
        let part1_ref = ref_property(node, "Part1");
        let part0 = part0_ref
            .and_then(|referent| dom.instance(referent))
            .filter(|part| part_names.contains_key(&part.referent().get()));
        let part1 = part1_ref
            .and_then(|referent| dom.instance(referent))
            .filter(|part| part_names.contains_key(&part.referent().get()));
        let c0 = cframe_property(node, "C0");
        let c1 = cframe_property(node, "C1");
        let enabled = bool_property(node, "Enabled", true);
        motors.push(Motor6D {
            part0: part0.as_ref().map(Instance::name),
            part1: part1.as_ref().map(Instance::name),
            c0,
            c1,
            enabled,
        });
        joints.push(JointRef {
            motor: node.clone(),
            part1,
            c0,
            c1,
        });
    }
    let rig_parts: Vec<RigPart> = parts
        .iter()
        .map(|(name, cframe)| RigPart::new(name.clone(), *cframe))
        .collect();
    RigSnapshot {
        rig: Rig::new(rig_parts, motors),
        joints,
        parts,
    }
}

fn rig_root(animator: &Instance) -> Option<Instance> {
    let mut current = animator.parent();
    while let Some(node) = current {
        if node.is_a("Model") {
            return Some(node);
        }
        current = node.parent();
    }
    animator.parent()
}
