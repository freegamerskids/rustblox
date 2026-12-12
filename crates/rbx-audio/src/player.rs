//! The advanced `AudioPlayer` playback state machine.

use crate::error::{AudioError, AudioResult, clamp_checked};
use crate::sound::TimeRange;

/// An event emitted by an [`AudioPlayer`].
///
/// The advanced player has no `Played`, `Stopped` or `Loaded` event; callers
/// watch `IsPlaying` for those transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerEvent {
    /// A non-looped playback reached the end of its range.
    Ended,
    /// A looping playback wrapped from its loop end to its loop start.
    Looped,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ScheduledAction {
    Play,
    Stop,
}

/// One pending scheduled action.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Scheduled {
    id: i64,
    at: f64,
    action: ScheduledAction,
}

/// The advanced `AudioPlayer` instance data.
#[derive(Debug, Clone)]
pub struct AudioPlayer {
    asset: String,
    auto_load: bool,
    auto_play: bool,
    is_playing: bool,
    playhead_active: bool,
    is_ready: bool,
    looping: bool,
    loop_region: TimeRange,
    playback_region: TimeRange,
    playback_speed: f64,
    time_length: f64,
    time_position: f64,
    volume: f32,
    next_action_id: i64,
    pending: Vec<Scheduled>,
    events: Vec<PlayerEvent>,
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioPlayer {
    /// Creates a player with every property at its documented default.
    #[must_use]
    pub fn new() -> Self {
        Self {
            asset: String::new(),
            auto_load: true,
            auto_play: false,
            is_playing: false,
            playhead_active: false,
            is_ready: false,
            looping: false,
            loop_region: TimeRange::DEFAULT,
            playback_region: TimeRange::DEFAULT,
            playback_speed: 1.0,
            time_length: 0.0,
            time_position: 0.0,
            volume: 1.0,
            next_action_id: 1,
            pending: Vec::new(),
            events: Vec::new(),
        }
    }

    /// The current asset reference.
    #[must_use]
    pub fn asset(&self) -> &str {
        &self.asset
    }

    /// Replaces the asset reference.
    ///
    /// `IsReady` becomes false, `TimeLength` and `TimePosition` become 0,
    /// playback stops and pending scheduled actions are cancelled. Loading
    /// starts when `AutoLoad` is true.
    pub fn set_asset(&mut self, asset: impl Into<String>) {
        self.asset = asset.into();
        self.is_ready = false;
        self.time_length = 0.0;
        self.time_position = 0.0;
        self.is_playing = false;
        self.playhead_active = false;
        self.pending.clear();
    }

    /// Clears the loaded asset and every playback value, as
    /// `AudioTextToSpeech:Unload` and `VideoPlayer:Unload` do.
    ///
    /// `IsReady` becomes false, `TimeLength` and `TimePosition` become 0 and
    /// pending scheduled actions are cancelled. The asset property is cleared
    /// too, so a later write of the same asset starts a fresh load.
    pub fn unload(&mut self) {
        self.set_asset("");
        self.events.clear();
    }

    /// `AutoLoad`.
    #[must_use]
    pub const fn auto_load(&self) -> bool {
        self.auto_load
    }

    /// Writes `AutoLoad`.
    pub fn set_auto_load(&mut self, auto_load: bool) {
        self.auto_load = auto_load;
    }

    /// `AutoPlay`.
    #[must_use]
    pub const fn auto_play(&self) -> bool {
        self.auto_play
    }

    /// Writes `AutoPlay`.
    pub fn set_auto_play(&mut self, auto_play: bool) {
        self.auto_play = auto_play;
    }

    /// Reports that the asset finished loading.
    pub fn on_loaded(&mut self, duration: f64) {
        self.is_ready = true;
        self.time_length = duration.max(0.0);
    }

    /// `IsReady`.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.is_ready
    }

    /// `IsPlaying`: true while playing or scheduled to play.
    #[must_use]
    pub const fn is_playing(&self) -> bool {
        self.is_playing
    }

    /// Whether the playhead is actually running now, excluding a scheduled
    /// start that has not fired yet.
    #[must_use]
    pub const fn is_advancing(&self) -> bool {
        self.playhead_active
    }

    /// `TimeLength` in seconds.
    #[must_use]
    pub const fn time_length(&self) -> f64 {
        self.time_length
    }

    /// `TimePosition` in asset seconds.
    #[must_use]
    pub const fn time_position(&self) -> f64 {
        self.time_position
    }

    /// The clamped `Volume` in `0..=10`.
    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    /// Writes `Volume`; clamps to `0..=10` and rejects NaN.
    pub fn set_volume(&mut self, volume: f32) -> AudioResult<()> {
        self.volume = clamp_checked(volume, 0.0, 10.0)?;
        Ok(())
    }

    /// The clamped `PlaybackSpeed` in `0..=20`.
    #[must_use]
    pub const fn playback_speed(&self) -> f64 {
        self.playback_speed
    }

    /// Writes `PlaybackSpeed`; clamps to `0..=20` and rejects NaN.
    pub fn set_playback_speed(&mut self, speed: f64) -> AudioResult<()> {
        if speed.is_nan() {
            return Err(AudioError::NotANumber);
        }
        self.playback_speed = speed.clamp(0.0, 20.0);
        Ok(())
    }

    /// `Looping`.
    #[must_use]
    pub const fn looping(&self) -> bool {
        self.looping
    }

    /// Writes `Looping`.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    /// `PlaybackRegion`.
    #[must_use]
    pub const fn playback_region(&self) -> TimeRange {
        self.playback_region
    }

    /// Writes `PlaybackRegion`; a NaN endpoint or a minimum greater than the
    /// maximum is rejected.
    pub fn set_playback_region(&mut self, min: f64, max: f64) -> AudioResult<()> {
        self.playback_region = TimeRange::try_new(min, max)?;
        Ok(())
    }

    /// `LoopRegion`.
    #[must_use]
    pub const fn loop_region(&self) -> TimeRange {
        self.loop_region
    }

    /// Writes `LoopRegion`; a NaN endpoint or a minimum greater than the
    /// maximum is rejected.
    pub fn set_loop_region(&mut self, min: f64, max: f64) -> AudioResult<()> {
        self.loop_region = TimeRange::try_new(min, max)?;
        Ok(())
    }

    /// Seeks the playhead. A seek never fires `Looped`; NaN is rejected and
    /// negative values clamp to 0.
    pub fn set_time_position(&mut self, position: f64) -> AudioResult<()> {
        if position.is_nan() {
            return Err(AudioError::NotANumber);
        }
        self.time_position = position.max(0.0);
        Ok(())
    }

    /// The effective playback range after region clamping.
    #[must_use]
    pub fn effective_playback_range(&self) -> (f64, f64) {
        let length = self.time_length;
        if self.playback_region.min() == self.playback_region.max() {
            return (0.0, length);
        }
        let start = self.playback_region.min().clamp(0.0, length);
        let end = self.playback_region.max().clamp(0.0, length);
        if end <= start {
            (0.0, length)
        } else {
            (start, end)
        }
    }

    /// The effective loop window after region clamping.
    #[must_use]
    pub fn effective_loop_range(&self) -> (f64, f64) {
        let (start, end) = self.effective_playback_range();
        if self.loop_region.min() == self.loop_region.max() {
            return (start, end);
        }
        let loop_start = self.loop_region.min().max(start).clamp(start, end);
        let loop_end = self.loop_region.max().clamp(start, end);
        if loop_end <= loop_start {
            (start, end)
        } else {
            (loop_start, loop_end)
        }
    }

    /// `Play(atTime?)`.
    ///
    /// With no time the action is immediate and `None` is returned. With a
    /// time the action is scheduled against the mixer clock and a unique
    /// action id is returned. Calling it while already playing (or scheduled
    /// to play) is a no-op.
    pub fn play(&mut self, at_time: Option<f64>) -> Option<i64> {
        if self.is_playing {
            return None;
        }
        match at_time {
            None => {
                self.is_playing = true;
                self.playhead_active = true;
                None
            }
            Some(at) => {
                self.is_playing = true;
                let id = self.allocate_action_id();
                self.pending.push(Scheduled {
                    id,
                    at,
                    action: ScheduledAction::Play,
                });
                Some(id)
            }
        }
    }

    /// `Stop(atTime?)`.
    ///
    /// An immediate stop clears `IsPlaying` and keeps the position. A
    /// scheduled stop leaves both alone until the mixer reaches its time.
    pub fn stop(&mut self, at_time: Option<f64>) -> Option<i64> {
        match at_time {
            None => {
                self.is_playing = false;
                self.playhead_active = false;
                None
            }
            Some(at) => {
                let id = self.allocate_action_id();
                self.pending.push(Scheduled {
                    id,
                    at,
                    action: ScheduledAction::Stop,
                });
                Some(id)
            }
        }
    }

    /// `Cancel(actionId)`; true when a pending action was removed.
    pub fn cancel(&mut self, action_id: Option<i64>) -> bool {
        let Some(action_id) = action_id else {
            return false;
        };
        let before = self.pending.len();
        let cancelled: Option<Scheduled> = self
            .pending
            .iter()
            .find(|scheduled| scheduled.id == action_id)
            .copied();
        self.pending.retain(|scheduled| scheduled.id != action_id);
        if self.pending.len() != before {
            if let Some(scheduled) = cancelled
                && scheduled.action == ScheduledAction::Play
            {
                self.recompute_is_playing();
            }
            true
        } else {
            false
        }
    }

    /// The unique id for the next scheduled action.
    fn allocate_action_id(&mut self) -> i64 {
        let id = self.next_action_id;
        self.next_action_id += 1;
        id
    }

    /// Recomputes `IsPlaying` after a cancellation: it is true while the
    /// playhead runs or a scheduled `Play` remains.
    fn recompute_is_playing(&mut self) {
        self.is_playing = self.playhead_active
            || self
                .pending
                .iter()
                .any(|scheduled| scheduled.action == ScheduledAction::Play);
    }

    /// Advances the mixer to `mixer_time` by `dt` seconds.
    ///
    /// Pending actions whose time is at or before `mixer_time` apply first,
    /// in time order and then id order. An active playhead then advances by
    /// `PlaybackSpeed * dt` asset seconds and resolves its region boundary.
    pub fn advance(&mut self, mixer_time: f64, dt: f64) {
        self.apply_due_actions(mixer_time);
        if !self.playhead_active || !self.is_ready || self.time_length <= 0.0 {
            return;
        }
        if !dt.is_finite() || dt <= 0.0 || self.playback_speed <= 0.0 {
            return;
        }
        let step = self.playback_speed * dt;
        let (_, end) = self.effective_playback_range();
        let (loop_start, loop_end) = self.effective_loop_range();
        self.time_position += step;
        if self.looping && loop_end > loop_start {
            if self.time_position >= loop_end {
                let length = loop_end - loop_start;
                let overflow = self.time_position - loop_end;
                let (wraps, remainder) = if overflow.is_finite() {
                    ((overflow / length).floor() as u64 + 1, overflow % length)
                } else {
                    (crate::sound::MAX_LOOP_EVENTS_PER_ADVANCE, 0.0)
                };
                self.time_position = loop_start + remainder;
                let emitted = wraps.min(crate::sound::MAX_LOOP_EVENTS_PER_ADVANCE);
                for _ in 0..emitted {
                    self.events.push(PlayerEvent::Looped);
                }
                if wraps > emitted {
                    self.events.push(PlayerEvent::Looped);
                }
            }
        } else if self.time_position >= end {
            self.time_position = 0.0;
            self.playhead_active = false;
            self.is_playing = false;
            self.events.push(PlayerEvent::Ended);
        }
    }

    /// Applies every pending action due at `mixer_time`.
    fn apply_due_actions(&mut self, mixer_time: f64) {
        self.pending
            .sort_by(|a, b| a.at.total_cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        let mut due = Vec::new();
        self.pending.retain(|scheduled| {
            if scheduled.at <= mixer_time {
                due.push(*scheduled);
                false
            } else {
                true
            }
        });
        for scheduled in due {
            match scheduled.action {
                ScheduledAction::Play => {
                    self.is_playing = true;
                    self.playhead_active = true;
                }
                ScheduledAction::Stop => {
                    self.is_playing = false;
                    self.playhead_active = false;
                }
            }
        }
        if self.pending.is_empty() && !self.playhead_active {
            self.is_playing = false;
        }
    }

    /// `GetPlaybackState()`: `"Playing"` while playing or scheduled, otherwise
    /// `"Stopped"`.
    #[must_use]
    pub fn playback_state(&self) -> &'static str {
        if self.is_playing {
            "Playing"
        } else {
            "Stopped"
        }
    }

    /// A position scheduled to start playback at, if a `Play` action is
    /// pending.
    #[must_use]
    pub fn pending_play_time(&self) -> Option<f64> {
        self.pending
            .iter()
            .filter(|scheduled| scheduled.action == ScheduledAction::Play)
            .map(|scheduled| scheduled.at)
            .min_by(f64::total_cmp)
    }

    /// The events queued since the last drain.
    #[must_use]
    pub fn events(&self) -> &[PlayerEvent] {
        &self.events
    }

    /// Removes and returns every queued event.
    pub fn take_events(&mut self) -> Vec<PlayerEvent> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded_player() -> AudioPlayer {
        let mut player = AudioPlayer::new();
        player.set_asset("rbxassetid://8");
        player.on_loaded(8.0);
        player
    }

    #[test]
    fn t12_playback_state() {
        let mut player = AudioPlayer::new();
        assert!(!player.is_playing());
        assert!(!player.is_ready());
        assert_eq!(player.time_position(), 0.0);

        player.set_asset("asset");
        player.on_loaded(8.0);
        assert!(player.is_ready());
        assert_eq!(player.time_length(), 8.0);
        assert!(player.take_events().is_empty());

        assert_eq!(player.play(None), None);
        assert!(player.is_playing());
        assert!(player.take_events().is_empty());

        player.advance(3.0, 3.0);
        assert_eq!(player.time_position(), 3.0);

        assert_eq!(player.stop(None), None);
        assert!(!player.is_playing());
        assert_eq!(player.time_position(), 3.0);

        player.play(None);
        assert!(player.is_playing());
        player.advance(6.0, 5.0);
        assert!(!player.is_playing());
        assert_eq!(player.time_position(), 0.0);
        assert_eq!(player.take_events(), [PlayerEvent::Ended]);
    }

    #[test]
    fn t12_scheduling_and_cancellation() {
        let mut player = loaded_player();
        let t = 10.0;
        let id = player.play(Some(t + 2.0)).unwrap();
        assert!(player.is_playing());
        player.advance(t + 1.0, 1.0);
        assert_eq!(player.time_position(), 0.0);
        assert!(!player.cancel(None));
        assert!(player.cancel(Some(id)));
        assert!(!player.is_playing());
        assert!(!player.cancel(Some(id)));

        let first = player.play(Some(t + 2.0)).unwrap();
        let second = player.play(Some(100.0));
        assert_eq!(second, None, "already scheduled, so play is a no-op");
        player.advance(t + 2.0, 0.0);
        assert!(player.is_playing());
        assert_eq!(player.time_position(), 0.0);
        assert!(!player.cancel(Some(first)));
        player.advance(t + 3.0, 1.0);
        assert_eq!(player.time_position(), 1.0);
    }

    #[test]
    fn t12_past_time_applies_on_next_update() {
        let mut player = loaded_player();
        player.play(Some(1.0));
        player.advance(5.0, 1.0);
        assert_eq!(player.time_position(), 1.0);
        assert!(player.is_playing());
    }

    #[test]
    fn t12_two_scheduled_actions_are_independent() {
        let mut player = loaded_player();
        let play_id = player.play(Some(20.0)).unwrap();
        player.advance(19.0, 0.0);
        let stop_id = player.stop(Some(21.0)).unwrap();
        assert_ne!(play_id, stop_id);
        player.advance(20.0, 0.0);
        assert!(player.is_playing());
        // The scheduled stop has not fired yet, so it can still be cancelled.
        assert!(player.cancel(Some(stop_id)));
        player.advance(21.0, 0.0);
        assert!(player.is_playing());
        assert!(!player.cancel(Some(stop_id)));
    }

    #[test]
    fn t12_looping_and_speed() {
        let mut player = loaded_player();
        player.set_looping(true);
        player.set_loop_region(2.0, 4.0).unwrap();
        player.play(None);
        player.advance(1.0, 1.0);
        assert_eq!(player.time_position(), 1.0);
        player.advance(2.0, 1.0);
        assert_eq!(player.time_position(), 2.0);
        player.advance(3.0, 1.0);
        assert_eq!(player.time_position(), 3.0);
        assert!(player.take_events().is_empty());
        player.advance(4.0, 1.0);
        assert_eq!(player.time_position(), 2.0);
        assert_eq!(player.take_events(), [PlayerEvent::Looped]);
        player.advance(100.0, 10.0);
        assert!(player.is_playing());
        assert!(
            player
                .take_events()
                .iter()
                .all(|event| *event == PlayerEvent::Looped)
        );

        let mut fast = loaded_player();
        fast.set_playback_speed(2.0).unwrap();
        fast.play(None);
        fast.advance(1.0, 1.0);
        assert_eq!(fast.time_position(), 2.0);

        let mut still = loaded_player();
        still.set_playback_speed(0.0).unwrap();
        still.play(None);
        still.advance(10.0, 10.0);
        assert!(still.is_playing());
        assert_eq!(still.time_position(), 0.0);
        assert!(still.take_events().is_empty());
    }

    #[test]
    fn t14_player_clamping() {
        let mut player = AudioPlayer::new();
        player.set_volume(12.0).unwrap();
        assert_eq!(player.volume(), 10.0);
        player.set_playback_speed(-1.0).unwrap();
        assert_eq!(player.playback_speed(), 0.0);
        assert_eq!(player.set_volume(f32::NAN), Err(AudioError::NotANumber));
        assert_eq!(
            player.set_playback_speed(f64::NAN),
            Err(AudioError::NotANumber)
        );
    }

    #[test]
    fn playback_state_strings() {
        let mut player = loaded_player();
        assert_eq!(player.playback_state(), "Stopped");
        player.play(Some(50.0));
        assert_eq!(player.playback_state(), "Playing");
        player.stop(None);
        assert_eq!(player.playback_state(), "Stopped");
    }
}
