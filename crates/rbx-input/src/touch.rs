//! Touch contacts and the gesture recognizer.
//!
//! Contacts are owned here in creation order. The service drives the
//! low-level `InputBegan`/`InputChanged`/`InputEnded` and `Touch*` aliases;
//! [`TouchTracker::evaluate`] then runs after the low-level events of a batch
//! and emits the gesture events in the fixed order the spec defines.

use std::collections::HashSet;

use rbx_math::Vector2;

use crate::enums::{SwipeDirection, UserInputState};
use crate::events::InputEvent;
use crate::gui::{GuiHitTest, GuiPointer, GuiPointerKind, GuiTarget};
use crate::object::InputObject;

/// Movement in GUI pixels before a contact stops being a tap or begins a drag.
pub const TOUCH_SLOP: f32 = 10.0;
/// Maximum press-to-release time for a tap, in milliseconds.
pub const TAP_MAX_DURATION: f32 = 500.0;
/// Time at which a still contact becomes a long press, in milliseconds.
pub const LONG_PRESS_DURATION: f32 = 500.0;
/// Minimum release displacement for a swipe, in GUI pixels.
pub const SWIPE_MIN_DISTANCE: f32 = 50.0;
/// Minimum release speed for a swipe, in pixels per second.
pub const SWIPE_MIN_SPEED: f32 = 1000.0;
/// Scale change before a pinch begins.
pub const PINCH_MIN_SCALE: f32 = 0.02;
/// Angle change in degrees before a rotate begins.
pub const ROTATE_MIN_ANGLE: f32 = 2.0;
/// Minimum interval before a remaining contact can start a one-finger
/// gesture after a two-finger gesture ends, in milliseconds.
pub const GESTURE_END_GRACE: f32 = 100.0;

/// One active or just-ended touch contact.
#[derive(Debug, Clone)]
pub(crate) struct TouchContact {
    /// The host contact identifier.
    pub id: u64,
    /// The live script-visible object.
    pub input: InputObject,
    /// Position when the contact started, in GUI space.
    pub start_position: Vector2,
    /// Current position, in GUI space.
    pub position: Vector2,
    /// Position at the start of the current batch.
    pub batch_start_position: Vector2,
    /// Position of the last reported `Change`.
    pub previous_reported: Vector2,
    /// Batch timestamp of the start, in milliseconds.
    pub start_time: f32,
    /// Whether a `TouchLongPress Begin` is active.
    pub long_press_active: bool,
    /// Whether `TouchDrag` has fired for this contact.
    pub drag_fired: bool,
    /// Whether a second contact cancelled this contact's tap recognition.
    pub tap_cancelled: bool,
    /// Whether this contact was ever part of a multi-touch sequence.
    pub multi_touch: bool,
    /// Whether the contact ended in the current batch.
    pub ended: bool,
    /// Whether the OS or engine cancelled the contact.
    pub cancelled: bool,
    /// Whether the low-level end phase was consumed by the GUI.
    pub end_processed: bool,
    /// The GUI object that captured the press, if any.
    pub capture: Option<GuiTarget>,
}

#[derive(Debug)]
struct PairState {
    ids: [u64; 2],
    start_distance: f32,
    start_angle: f32,
    pinch_started: bool,
    rotate_started: bool,
    last_scale: f32,
    last_rotation: f32,
}

#[derive(Debug)]
struct PanState {
    start_centroid: Vector2,
    last_centroid: Vector2,
}

#[derive(Debug)]
struct GraceState {
    id: u64,
    until: f32,
}

#[derive(Default)]
struct PendingGestures {
    long_press: Vec<(UserInputState, Vec<Vector2>)>,
    drag: Vec<(SwipeDirection, u32)>,
    swipe: Vec<(SwipeDirection, u32)>,
    pan: Option<(UserInputState, Vec<Vector2>, Vector2, Vector2)>,
    pinch: Option<(UserInputState, Vec<Vector2>, f32, f32)>,
    rotate: Option<(UserInputState, Vec<Vector2>, f32, f32)>,
    taps: Vec<(Vec<Vector2>, bool)>,
    tap_world: Vec<Vector2>,
}

/// The per-client touch gesture state machine.
#[derive(Debug, Default)]
pub(crate) struct TouchTracker {
    contacts: Vec<TouchContact>,
    pair: Option<PairState>,
    pair_blocked: bool,
    pan: Option<PanState>,
    grace: Option<GraceState>,
    cancel_long_press: HashSet<u64>,
    last_time: f32,
}

impl TouchTracker {
    /// Whether any contact is currently active.
    pub fn has_contacts(&self) -> bool {
        !self.contacts.is_empty()
    }

    /// Finds a contact by host id.
    pub fn get(&self, id: u64) -> Option<&TouchContact> {
        self.contacts.iter().find(|contact| contact.id == id)
    }

    /// Finds a contact by host id mutably.
    pub fn get_mut(&mut self, id: u64) -> Option<&mut TouchContact> {
        self.contacts.iter_mut().find(|contact| contact.id == id)
    }

    /// All contacts, in start order.
    pub fn contacts(&self) -> &[TouchContact] {
        &self.contacts
    }

    /// Records the start of a batch: every contact snapshots its position for
    /// end-of-gesture reporting.
    pub fn begin_batch(&mut self, _time: f32) {
        for contact in &mut self.contacts {
            contact.batch_start_position = contact.position;
            contact.ended = false;
            contact.cancelled = false;
            contact.end_processed = false;
        }
    }

    /// Adds a contact. A second contact cancels the tap and long-press
    /// candidates of the contacts already down.
    pub fn start_contact(&mut self, id: u64, input: InputObject, position: Vector2, time: f32) {
        let existing: Vec<usize> = self
            .contacts
            .iter()
            .enumerate()
            .filter(|(_, contact)| !contact.ended)
            .map(|(index, _)| index)
            .collect();
        if !existing.is_empty() {
            for &index in &existing {
                self.contacts[index].tap_cancelled = true;
                self.contacts[index].multi_touch = true;
                if self.contacts[index].long_press_active {
                    self.cancel_long_press.insert(self.contacts[index].id);
                }
            }
        }
        self.contacts.push(TouchContact {
            id,
            input,
            start_position: position,
            position,
            batch_start_position: position,
            previous_reported: position,
            start_time: time,
            long_press_active: false,
            drag_fired: false,
            tap_cancelled: !existing.is_empty(),
            multi_touch: !existing.is_empty(),
            ended: false,
            cancelled: false,
            end_processed: false,
            capture: None,
        });
        self.grace = None;
        self.last_time = time;
    }

    /// Updates a contact's position.
    pub fn move_contact(&mut self, id: u64, position: Vector2, time: f32) {
        if let Some(contact) = self.get_mut(id) {
            contact.position = position;
            self.last_time = time;
        }
    }

    /// Marks a contact ended or cancelled.
    pub fn end_contact(&mut self, id: u64, cancelled: bool, processed: bool, time: f32) {
        if let Some(contact) = self.get_mut(id) {
            contact.ended = true;
            contact.cancelled = cancelled;
            contact.end_processed = processed;
        }
        self.last_time = time;
    }

    /// Drops contacts that ended in the previous batch.
    pub fn remove_ended(&mut self) {
        self.contacts.retain(|contact| !contact.ended);
        self.cancel_long_press.clear();
    }

    fn active_ids(&self) -> Vec<u64> {
        self.contacts
            .iter()
            .filter(|contact| !contact.ended)
            .map(|contact| contact.id)
            .collect()
    }

    fn active_positions(&self) -> Vec<Vector2> {
        self.contacts
            .iter()
            .filter(|contact| !contact.ended)
            .map(|contact| contact.position)
            .collect()
    }

    fn grace_blocks(&self, id: u64, time: f32) -> bool {
        self.grace
            .as_ref()
            .is_some_and(|grace| grace.id == id && time < grace.until)
    }

    /// Runs gesture recognition for one batch and appends the events in the
    /// fixed order `LongPress`, `Drag`, `Swipe`, `Pan`, `Pinch`, `Rotate`,
    /// then `Tap`.
    pub fn evaluate(
        &mut self,
        time: f32,
        gui: &mut dyn GuiHitTest,
        events: &mut Vec<InputEvent>,
        core_consumed: bool,
    ) {
        let delta_seconds = ((time - self.last_time) / 1000.0).max(0.0);
        self.last_time = time;
        let mut pending = PendingGestures::default();
        let active_ids = self.active_ids();
        let active_positions = self.active_positions();
        let active_count = active_ids.len();

        self.run_long_press(time, &active_ids, &mut pending);

        let pair_events = self.run_pair(time, delta_seconds, active_count, &mut pending);

        if active_count == 1 {
            self.run_one_finger(time, delta_seconds, &active_ids, &mut pending, pair_events);
        } else if active_count >= 2 {
            self.run_multi_finger(
                time,
                delta_seconds,
                &active_positions,
                &mut pending,
                pair_events,
            );
        }

        self.run_release_gestures(time, &mut pending, gui);

        let positions = if active_positions.is_empty() {
            self.contacts
                .iter()
                .filter(|contact| contact.ended)
                .map(|contact| contact.position)
                .collect()
        } else {
            active_positions
        };

        for (state, positions) in pending.long_press {
            let processed = gesture_processed(gui, &positions, core_consumed);
            events.push(InputEvent::TouchLongPress {
                touch_positions: positions,
                state,
                game_processed_event: processed,
            });
        }
        for (direction, number_of_touches) in pending.drag {
            let processed = gesture_processed(gui, &positions, core_consumed);
            events.push(InputEvent::TouchDrag {
                drag_direction: direction,
                number_of_touches,
                game_processed_event: processed,
            });
        }
        for (direction, number_of_touches) in pending.swipe {
            let processed = gesture_processed(gui, &positions, core_consumed);
            events.push(InputEvent::TouchSwipe {
                swipe_direction: direction,
                number_of_touches,
                game_processed_event: processed,
            });
        }
        if let Some((state, positions, translation, velocity)) = pending.pan {
            let processed = gesture_processed(gui, &positions, core_consumed);
            events.push(InputEvent::TouchPan {
                touch_positions: positions,
                total_translation: translation,
                velocity,
                state,
                game_processed_event: processed,
            });
        }
        if let Some((state, positions, scale, velocity)) = pending.pinch {
            let processed = gesture_processed(gui, &positions, core_consumed);
            events.push(InputEvent::TouchPinch {
                touch_positions: positions,
                scale,
                velocity,
                state,
                game_processed_event: processed,
            });
        }
        if let Some((state, positions, rotation, velocity)) = pending.rotate {
            let processed = gesture_processed(gui, &positions, core_consumed);
            events.push(InputEvent::TouchRotate {
                touch_positions: positions,
                rotation,
                velocity,
                state,
                game_processed_event: processed,
            });
        }
        for (positions, processed) in pending.taps {
            events.push(InputEvent::TouchTap {
                touch_positions: positions,
                game_processed_event: processed,
            });
        }
        for position in pending.tap_world {
            events.push(InputEvent::TouchTapInWorld {
                position,
                processed_by_ui: false,
            });
        }
    }

    fn run_long_press(&mut self, time: f32, active_ids: &[u64], pending: &mut PendingGestures) {
        let cancel: Vec<u64> = self.cancel_long_press.drain().collect();
        for id in cancel {
            if let Some(index) = self.contacts.iter().position(|contact| contact.id == id)
                && self.contacts[index].long_press_active
            {
                self.contacts[index].long_press_active = false;
                pending
                    .long_press
                    .push((UserInputState::Cancel, vec![self.contacts[index].position]));
            }
        }
        for index in 0..self.contacts.len() {
            let ended = self.contacts[index].ended;
            let cancelled = self.contacts[index].cancelled;
            let long_press_active = self.contacts[index].long_press_active;
            let position = self.contacts[index].position;
            let start_position = self.contacts[index].start_position;
            let start_time = self.contacts[index].start_time;
            let tap_cancelled = self.contacts[index].tap_cancelled;
            let id = self.contacts[index].id;
            if ended {
                if long_press_active {
                    let state = if cancelled {
                        UserInputState::Cancel
                    } else {
                        UserInputState::End
                    };
                    self.contacts[index].long_press_active = false;
                    pending.long_press.push((state, vec![position]));
                }
                continue;
            }
            let moved = (position - start_position).magnitude();
            if moved > TOUCH_SLOP {
                if long_press_active {
                    self.contacts[index].long_press_active = false;
                    pending
                        .long_press
                        .push((UserInputState::Cancel, vec![position]));
                }
                continue;
            }
            if !long_press_active
                && time - start_time >= LONG_PRESS_DURATION
                && active_ids.len() == 1
                && !tap_cancelled
                && !self.grace_blocks(id, time)
            {
                self.contacts[index].long_press_active = true;
                pending
                    .long_press
                    .push((UserInputState::Begin, vec![position]));
            }
        }
    }

    /// Evaluates the two-finger pair. Returns whether a pinch or rotate event
    /// was produced in this batch, so one-finger and pan logic can defer.
    fn run_pair(
        &mut self,
        time: f32,
        delta_seconds: f32,
        active_count: usize,
        pending: &mut PendingGestures,
    ) -> bool {
        let mut produced = false;
        if let Some(pair) = self.pair.as_ref() {
            let members = pair.ids;
            let member_states: Vec<Option<(bool, bool, Vector2)>> = members
                .iter()
                .map(|&id| {
                    self.contacts
                        .iter()
                        .find(|contact| contact.id == id)
                        .map(|contact| {
                            (
                                contact.ended,
                                contact.cancelled,
                                contact.batch_start_position,
                            )
                        })
                })
                .collect();
            let any_ended = member_states
                .iter()
                .any(|state| state.as_ref().is_some_and(|(ended, _, _)| *ended));
            let any_missing = member_states.iter().any(Option::is_none);
            if any_ended || any_missing {
                let cancelled = member_states
                    .iter()
                    .any(|state| state.as_ref().is_some_and(|(_, cancelled, _)| *cancelled));
                let positions: Vec<Vector2> = member_states
                    .iter()
                    .filter_map(|state| state.as_ref().map(|(_, _, position)| *position))
                    .collect();
                if let Some(pair) = self.pair.take() {
                    let state = if cancelled {
                        UserInputState::Cancel
                    } else {
                        UserInputState::End
                    };
                    let (scale, rotation) = pair_values(&pair, &positions);
                    if pair.pinch_started {
                        pending.pinch = Some((state, positions.clone(), scale, 0.0));
                    }
                    if pair.rotate_started {
                        pending.rotate = Some((state, positions, rotation, 0.0));
                    }
                    let remaining = members
                        .iter()
                        .find(|&&id| active_count > 0 && active_ids_contains(&self.contacts, id));
                    if let Some(&id) = remaining
                        && active_count >= 1
                    {
                        self.grace = Some(GraceState {
                            id,
                            until: time + GESTURE_END_GRACE,
                        });
                    }
                }
                produced = true;
            } else if active_count > 2 {
                let positions: Vec<Vector2> = member_states
                    .iter()
                    .filter_map(|state| state.as_ref().map(|(_, _, position)| *position))
                    .collect();
                if let Some(pair) = self.pair.take() {
                    let (scale, rotation) = pair_values(&pair, &positions);
                    if pair.pinch_started {
                        pending.pinch = Some((UserInputState::End, positions.clone(), scale, 0.0));
                    }
                    if pair.rotate_started {
                        pending.rotate = Some((UserInputState::End, positions, rotation, 0.0));
                    }
                }
                self.pair_blocked = true;
                produced = true;
            } else if active_count < 2 {
                self.pair = None;
            } else {
                let positions: Vec<Vector2> = members
                    .iter()
                    .map(|&id| {
                        self.contacts
                            .iter()
                            .find(|contact| contact.id == id)
                            .map(|contact| contact.position)
                            .unwrap_or_default()
                    })
                    .collect();
                let vector = positions[1] - positions[0];
                let distance = vector.magnitude();
                let mut pair = self.pair.take().expect("pair exists");
                let scale = if pair.start_distance > f32::EPSILON {
                    distance / pair.start_distance
                } else {
                    1.0
                };
                let angle = vector.y.atan2(vector.x).to_degrees();
                let rotation = normalize_degrees(angle - pair.start_angle);
                let pinch_begin = !pair.pinch_started && (scale - 1.0).abs() >= PINCH_MIN_SCALE;
                let rotate_begin = !pair.rotate_started && rotation.abs() >= ROTATE_MIN_ANGLE;
                if pinch_begin {
                    pair.pinch_started = true;
                    pair.last_scale = scale;
                    pending.pinch = Some((UserInputState::Begin, positions.clone(), scale, 0.0));
                    produced = true;
                } else if pair.pinch_started && (scale - pair.last_scale).abs() > 0.001 {
                    let velocity = if delta_seconds > 0.0 {
                        (scale - pair.last_scale) / delta_seconds
                    } else {
                        0.0
                    };
                    pair.last_scale = scale;
                    pending.pinch =
                        Some((UserInputState::Change, positions.clone(), scale, velocity));
                    produced = true;
                } else if pair.pinch_started {
                    pair.last_scale = scale;
                }
                if rotate_begin {
                    pair.rotate_started = true;
                    pair.last_rotation = rotation;
                    pending.rotate = Some((UserInputState::Begin, positions, rotation, 0.0));
                    produced = true;
                } else if pair.rotate_started && (rotation - pair.last_rotation).abs() > 0.01 {
                    let velocity = if delta_seconds > 0.0 {
                        (rotation - pair.last_rotation) / delta_seconds
                    } else {
                        0.0
                    };
                    pair.last_rotation = rotation;
                    pending.rotate = Some((UserInputState::Change, positions, rotation, velocity));
                    produced = true;
                } else if pair.rotate_started {
                    pair.last_rotation = rotation;
                }
                self.pair = Some(pair);
            }
        } else if active_count == 2 {
            self.pair_blocked = false;
            let ids = self.active_ids();
            let positions: Vec<Vector2> = self
                .contacts
                .iter()
                .filter(|contact| !contact.ended)
                .map(|contact| contact.position)
                .collect();
            if positions.len() == 2 {
                let vector = positions[1] - positions[0];
                self.pair = Some(PairState {
                    ids: [ids[0], ids[1]],
                    start_distance: vector.magnitude(),
                    start_angle: vector.y.atan2(vector.x).to_degrees(),
                    pinch_started: false,
                    rotate_started: false,
                    last_scale: 1.0,
                    last_rotation: 0.0,
                });
            }
            self.grace = None;
        } else if active_count < 2 {
            self.pair_blocked = false;
        }
        produced
    }

    fn run_one_finger(
        &mut self,
        time: f32,
        delta_seconds: f32,
        active_ids: &[u64],
        pending: &mut PendingGestures,
        pair_produced: bool,
    ) {
        let Some(&id) = active_ids.first() else {
            return;
        };
        let Some(contact) = self.get(id) else {
            return;
        };
        if self.grace_blocks(id, time) {
            return;
        }
        if self.pair.is_some() {
            return;
        }
        let position = contact.position;
        let movement = position - contact.start_position;
        if movement.magnitude() > TOUCH_SLOP && !contact.drag_fired && !contact.tap_cancelled {
            if let Some(contact) = self.get_mut(id) {
                contact.drag_fired = true;
            }
            pending.drag.push((
                SwipeDirection::from_delta(movement),
                u32::try_from(active_ids.len()).unwrap_or(1),
            ));
        }
        if pair_produced {
            if let Some((state, positions, translation, velocity)) = self.end_pan(time) {
                pending.pan = Some((state, positions, translation, velocity));
            }
            return;
        }
        if self.pan.is_none() && movement.magnitude() > TOUCH_SLOP {
            self.pan = Some(PanState {
                start_centroid: position,
                last_centroid: position,
            });
            pending.pan = Some((
                UserInputState::Begin,
                vec![position],
                Vector2::ZERO,
                Vector2::ZERO,
            ));
        } else if self.pan.is_some() {
            let centroid = position;
            let (translation, velocity) = self.pan_update(centroid, time, delta_seconds);
            pending.pan = Some((
                UserInputState::Change,
                vec![position],
                translation,
                velocity,
            ));
        }
    }

    fn run_multi_finger(
        &mut self,
        time: f32,
        delta_seconds: f32,
        positions: &[Vector2],
        pending: &mut PendingGestures,
        pair_produced: bool,
    ) {
        let centroid = centroid(positions);
        if pair_produced
            || self
                .pair
                .as_ref()
                .is_some_and(|pair| pair.pinch_started || pair.rotate_started)
        {
            if let Some((state, positions, translation, velocity)) = self.end_pan(time) {
                pending.pan = Some((state, positions, translation, velocity));
            }
            return;
        }
        if self.pan.is_none() {
            let earliest_move = self
                .contacts
                .iter()
                .filter(|contact| !contact.ended)
                .map(|contact| (contact.position - contact.start_position).magnitude())
                .fold(0.0_f32, f32::max);
            if earliest_move > TOUCH_SLOP {
                self.pan = Some(PanState {
                    start_centroid: centroid,
                    last_centroid: centroid,
                });
                pending.pan = Some((
                    UserInputState::Begin,
                    positions.to_vec(),
                    Vector2::ZERO,
                    Vector2::ZERO,
                ));
            }
        } else {
            let (translation, velocity) = self.pan_update(centroid, time, delta_seconds);
            pending.pan = Some((
                UserInputState::Change,
                positions.to_vec(),
                translation,
                velocity,
            ));
        }
    }

    fn pan_update(
        &mut self,
        centroid: Vector2,
        time: f32,
        delta_seconds: f32,
    ) -> (Vector2, Vector2) {
        let (translation, velocity) = match self.pan.as_ref() {
            Some(pan) => {
                let translation = centroid - pan.start_centroid;
                let velocity = if delta_seconds > 0.0 {
                    (centroid - pan.last_centroid) / delta_seconds
                } else {
                    Vector2::ZERO
                };
                (translation, velocity)
            }
            None => (Vector2::ZERO, Vector2::ZERO),
        };
        if let Some(pan) = self.pan.as_mut() {
            pan.last_centroid = centroid;
        }
        let _ = time;
        (translation, velocity)
    }

    fn end_pan(&mut self, _time: f32) -> Option<(UserInputState, Vec<Vector2>, Vector2, Vector2)> {
        let pan = self.pan.take()?;
        let positions: Vec<Vector2> = self
            .contacts
            .iter()
            .map(|contact| contact.batch_start_position)
            .collect();
        let centroid = centroid(&positions);
        let state = if self
            .contacts
            .iter()
            .any(|contact| contact.ended && contact.cancelled)
        {
            UserInputState::Cancel
        } else {
            UserInputState::End
        };
        Some((
            state,
            positions,
            centroid - pan.start_centroid,
            Vector2::ZERO,
        ))
    }

    fn run_release_gestures(
        &mut self,
        time: f32,
        pending: &mut PendingGestures,
        gui: &mut dyn GuiHitTest,
    ) {
        let ended: Vec<usize> = self
            .contacts
            .iter()
            .enumerate()
            .filter(|(_, contact)| contact.ended)
            .map(|(index, _)| index)
            .collect();
        let mut pending_pan_end = false;
        for index in ended {
            let contact = self.contacts[index].clone();
            if contact.cancelled {
                continue;
            }
            let displacement = contact.position - contact.start_position;
            let duration_ms = (time - contact.start_time).max(0.0);
            if !contact.tap_cancelled
                && !contact.multi_touch
                && !self.grace_blocks(contact.id, time)
            {
                let distance = displacement.magnitude();
                if distance >= SWIPE_MIN_DISTANCE {
                    let duration_seconds = duration_ms / 1000.0;
                    let speed = if duration_seconds > 0.0 {
                        distance / duration_seconds
                    } else {
                        0.0
                    };
                    if speed >= SWIPE_MIN_SPEED {
                        pending
                            .swipe
                            .push((SwipeDirection::from_delta(displacement), 1));
                    }
                }
                if distance <= TOUCH_SLOP
                    && duration_ms <= TAP_MAX_DURATION
                    && !contact.long_press_active
                {
                    pending
                        .taps
                        .push((vec![contact.position], contact.end_processed));
                    if !contact.end_processed {
                        let over_ui = !gui
                            .hit_test(GuiPointer {
                                position: contact.position,
                                kind: GuiPointerKind::Touch,
                            })
                            .is_empty();
                        if !over_ui {
                            pending.tap_world.push(contact.position);
                        }
                    }
                }
            }
            if self.pan.is_some() && !self.contacts.iter().any(|contact| !contact.ended) {
                pending_pan_end = true;
            }
        }
        if pending_pan_end
            && let Some((state, positions, translation, velocity)) = self.end_pan(time)
        {
            pending.pan = Some((state, positions, translation, velocity));
        }
    }

    /// Cancels every active gesture, used for a window focus loss or a device
    /// capability change. The state is reported as `Cancel`.
    pub fn cancel_all(
        &mut self,
        time: f32,
        gui: &mut dyn GuiHitTest,
        events: &mut Vec<InputEvent>,
        core_consumed: bool,
    ) {
        let positions: Vec<Vector2> = self
            .contacts
            .iter()
            .map(|contact| contact.position)
            .collect();
        let processed = gesture_processed(gui, &positions, core_consumed);
        for contact in &self.contacts {
            if contact.long_press_active {
                events.push(InputEvent::TouchLongPress {
                    touch_positions: vec![contact.position],
                    state: UserInputState::Cancel,
                    game_processed_event: processed,
                });
            }
        }
        if let Some(pan) = self.pan.take() {
            events.push(InputEvent::TouchPan {
                touch_positions: positions.clone(),
                total_translation: Vector2::ZERO,
                velocity: Vector2::ZERO,
                state: UserInputState::Cancel,
                game_processed_event: processed,
            });
            let _ = pan;
        }
        if let Some(pair) = self.pair.take() {
            if pair.pinch_started {
                events.push(InputEvent::TouchPinch {
                    touch_positions: positions.clone(),
                    scale: 1.0,
                    velocity: 0.0,
                    state: UserInputState::Cancel,
                    game_processed_event: processed,
                });
            }
            if pair.rotate_started {
                events.push(InputEvent::TouchRotate {
                    touch_positions: positions,
                    rotation: 0.0,
                    velocity: 0.0,
                    state: UserInputState::Cancel,
                    game_processed_event: processed,
                });
            }
        }
        self.grace = None;
        self.pair_blocked = false;
        self.cancel_long_press.clear();
        self.last_time = time;
    }

    /// Forgets every contact, for a focus loss after their low-level
    /// cancellations were delivered.
    pub fn clear(&mut self) {
        self.contacts.clear();
        self.pair = None;
        self.pan = None;
        self.grace = None;
        self.pair_blocked = false;
        self.cancel_long_press.clear();
    }
}

fn active_ids_contains(contacts: &[TouchContact], id: u64) -> bool {
    contacts
        .iter()
        .any(|contact| contact.id == id && !contact.ended)
}

fn centroid(positions: &[Vector2]) -> Vector2 {
    if positions.is_empty() {
        return Vector2::ZERO;
    }
    let mut sum = Vector2::ZERO;
    for position in positions {
        sum = sum + *position;
    }
    sum / positions.len() as f32
}

fn pair_values(pair: &PairState, positions: &[Vector2]) -> (f32, f32) {
    if positions.len() < 2 {
        return (1.0, 0.0);
    }
    let vector = positions[1] - positions[0];
    let scale = if pair.start_distance > f32::EPSILON {
        vector.magnitude() / pair.start_distance
    } else {
        1.0
    };
    let angle = vector.y.atan2(vector.x).to_degrees();
    (scale, normalize_degrees(angle - pair.start_angle))
}

fn normalize_degrees(angle: f32) -> f32 {
    let mut normalized = angle % 360.0;
    if normalized > 180.0 {
        normalized -= 360.0;
    } else if normalized <= -180.0 {
        normalized += 360.0;
    }
    normalized
}

/// The narrow gesture `gameProcessedEvent` rule: an `Active` element under the
/// gesture and a gesture handler in the same `ScreenGui`.
fn gesture_processed(gui: &mut dyn GuiHitTest, positions: &[Vector2], core_consumed: bool) -> bool {
    if core_consumed {
        return true;
    }
    let mut active_layers: HashSet<u64> = HashSet::new();
    let mut handler_layers: HashSet<u64> = HashSet::new();
    for position in positions {
        for target in gui.hit_test(GuiPointer {
            position: *position,
            kind: GuiPointerKind::Touch,
        }) {
            if target.active {
                active_layers.insert(target.screen_gui);
            }
            if target.gesture_handler {
                handler_layers.insert(target.screen_gui);
            }
        }
    }
    active_layers
        .iter()
        .any(|layer| handler_layers.contains(layer))
}
