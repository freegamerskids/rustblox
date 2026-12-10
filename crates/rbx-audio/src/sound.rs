//! The legacy `Sound` playback state machine.
//!
//! The state machine is driven by an explicit mixer clock: the host calls
//! [`Sound::advance`] with the seconds of mixer time it processed. Boundary
//! transitions (`Ended`, `DidLoop`) happen during that call, never on a
//! property read or write.

use crate::curve::{RollOffMode, legacy_rolloff_gain};
use crate::error::{AudioError, AudioResult};

/// The most `DidLoop` or `Looped` events one `advance` call materialises.
///
/// A mixer buffer is tiny compared with the loop window, so this bound is
/// only reachable with a pathological time step; beyond it the counter still
/// advances fully and a single event reports the final count.
pub const MAX_LOOP_EVENTS_PER_ADVANCE: u64 = 1_000_000;

/// A half-open time interval used by the playback and loop regions.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TimeRange {
    min: f64,
    max: f64,
}

impl TimeRange {
    /// The default `0..60000` range used by region properties.
    pub const DEFAULT: Self = Self {
        min: 0.0,
        max: 60_000.0,
    };

    /// Builds a range from two endpoints.
    ///
    /// Fails when the minimum exceeds the maximum or either endpoint is NaN.
    pub fn try_new(min: f64, max: f64) -> AudioResult<Self> {
        if min.is_nan() || max.is_nan() || min > max {
            Err(AudioError::InvalidRange)
        } else {
            Ok(Self { min, max })
        }
    }

    /// The lower endpoint.
    #[must_use]
    pub const fn min(self) -> f64 {
        self.min
    }

    /// The upper endpoint.
    #[must_use]
    pub const fn max(self) -> f64 {
        self.max
    }
}

/// An event emitted by a [`Sound`].
///
/// The host delivers these through the ordinary engine event queue; the
/// arguments are the values captured at the instant the event fired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundEvent {
    /// The asset finished loading.
    Loaded {
        /// The sound id at completion.
        sound_id: String,
    },
    /// `Play()` transitioned the sound to playing.
    Played {
        /// The sound id at the transition.
        sound_id: String,
    },
    /// `Pause()` transitioned a playing sound to paused.
    Paused {
        /// The sound id at the transition.
        sound_id: String,
    },
    /// `Resume()` transitioned a not-playing sound to playing.
    Resumed {
        /// The sound id at the transition.
        sound_id: String,
    },
    /// `Stop()` transitioned a playing sound to stopped.
    Stopped {
        /// The sound id at the transition.
        sound_id: String,
    },
    /// A non-looped playback reached the end of its range.
    Ended {
        /// The sound id at completion.
        sound_id: String,
    },
    /// A loop wrap occurred.
    DidLoop {
        /// The sound id at the wrap.
        sound_id: String,
        /// The loop number since the last `Stop()`, starting at 1.
        count: u64,
    },
}

/// The legacy `Sound` instance data and playback state.
///
/// Ids are plain integers so the crate stays independent of the DOM. The host
/// owns the loading state machine and calls [`Sound::on_loaded`] or
/// [`Sound::on_load_failed`] when a content provider finishes.
#[derive(Debug, Clone)]
pub struct Sound {
    id: u64,
    sound_id: String,
    volume: f32,
    playback_speed: f64,
    looped: bool,
    playing: bool,
    is_loaded: bool,
    time_length: f64,
    position: f64,
    scripted_position: Option<f64>,
    regions_enabled: bool,
    playback_region: TimeRange,
    loop_region: TimeRange,
    loop_count: u64,
    roll_off_mode: RollOffMode,
    roll_off_min_distance: f32,
    roll_off_max_distance: f32,
    events: Vec<SoundEvent>,
}

impl Sound {
    /// Creates a sound with every property at its documented default.
    #[must_use]
    pub fn new(id: u64) -> Self {
        Self {
            id,
            sound_id: String::new(),
            volume: 0.5,
            playback_speed: 1.0,
            looped: false,
            playing: false,
            is_loaded: false,
            time_length: 0.0,
            position: 0.0,
            scripted_position: None,
            regions_enabled: false,
            playback_region: TimeRange::DEFAULT,
            loop_region: TimeRange::DEFAULT,
            loop_count: 0,
            roll_off_mode: RollOffMode::Inverse,
            roll_off_min_distance: 10.0,
            roll_off_max_distance: 10_000.0,
            events: Vec::new(),
        }
    }

    /// The implementation id assigned at construction.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// The current asset reference string.
    #[must_use]
    pub fn sound_id(&self) -> &str {
        &self.sound_id
    }

    /// Replaces the asset reference.
    ///
    /// The loading state restarts: `IsLoaded` becomes false, `TimeLength`
    /// becomes 0, playback stops without an event and the position resets to
    /// 0. The scripted seek position is cleared as well, because the new asset
    /// has not been seeked within yet.
    pub fn set_sound_id(&mut self, sound_id: impl Into<String>) {
        self.sound_id = sound_id.into();
        self.is_loaded = false;
        self.time_length = 0.0;
        self.playing = false;
        self.position = 0.0;
        self.scripted_position = None;
        self.loop_count = 0;
    }

    /// Whether the asset is loaded.
    #[must_use]
    pub const fn is_loaded(&self) -> bool {
        self.is_loaded
    }

    /// The asset duration in seconds; 0 until the load succeeds.
    #[must_use]
    pub const fn time_length(&self) -> f64 {
        self.time_length
    }

    /// Reports a successful load of `duration` seconds and queues `Loaded`.
    pub fn on_loaded(&mut self, duration: f64) {
        self.is_loaded = true;
        self.time_length = duration.max(0.0);
        self.events.push(SoundEvent::Loaded {
            sound_id: self.sound_id.clone(),
        });
    }

    /// Reports a failed load. Playback stops without an event.
    pub fn on_load_failed(&mut self) {
        self.is_loaded = false;
        self.time_length = 0.0;
        self.playing = false;
    }

    /// The clamped `Volume` in `0..=10`.
    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    /// Writes `Volume`; the value is clamped to `0..=10`. NaN is rejected.
    pub fn set_volume(&mut self, volume: f32) -> AudioResult<()> {
        self.volume = crate::error::clamp_checked(volume, 0.0, 10.0)?;
        Ok(())
    }

    /// The clamped `PlaybackSpeed` in `0..=20`.
    #[must_use]
    pub const fn playback_speed(&self) -> f64 {
        self.playback_speed
    }

    /// Writes `PlaybackSpeed`; the value is clamped to `0..=20`. NaN is
    /// rejected.
    pub fn set_playback_speed(&mut self, speed: f64) -> AudioResult<()> {
        if speed.is_nan() {
            return Err(AudioError::NotANumber);
        }
        self.playback_speed = speed.clamp(0.0, 20.0);
        Ok(())
    }

    /// Whether the sound loops at the loop end.
    #[must_use]
    pub const fn looped(&self) -> bool {
        self.looped
    }

    /// Writes `Looped`.
    pub fn set_looped(&mut self, looped: bool) {
        self.looped = looped;
    }

    /// Whether `Playing` is true.
    #[must_use]
    pub const fn is_playing(&self) -> bool {
        self.playing
    }

    /// `IsPaused`, the negation of `Playing`.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        !self.playing
    }

    /// The live playhead in asset seconds.
    #[must_use]
    pub const fn time_position(&self) -> f64 {
        self.position
    }

    /// The playback-range switch.
    #[must_use]
    pub const fn playback_regions_enabled(&self) -> bool {
        self.regions_enabled
    }

    /// Enables or disables the playback and loop regions.
    pub fn set_playback_regions_enabled(&mut self, enabled: bool) {
        self.regions_enabled = enabled;
    }

    /// The raw `PlaybackRegion` property.
    #[must_use]
    pub const fn playback_region(&self) -> TimeRange {
        self.playback_region
    }

    /// Writes `PlaybackRegion`; a NaN endpoint or a minimum greater than the
    /// maximum is rejected and the previous range is kept.
    pub fn set_playback_region(&mut self, min: f64, max: f64) -> AudioResult<()> {
        self.playback_region = TimeRange::try_new(min, max)?;
        Ok(())
    }

    /// The raw `LoopRegion` property.
    #[must_use]
    pub const fn loop_region(&self) -> TimeRange {
        self.loop_region
    }

    /// Writes `LoopRegion`; a NaN endpoint or a minimum greater than the
    /// maximum is rejected and the previous range is kept.
    pub fn set_loop_region(&mut self, min: f64, max: f64) -> AudioResult<()> {
        self.loop_region = TimeRange::try_new(min, max)?;
        Ok(())
    }

    /// The legacy rolloff mode.
    #[must_use]
    pub const fn roll_off_mode(&self) -> RollOffMode {
        self.roll_off_mode
    }

    /// Writes the legacy rolloff mode.
    pub fn set_roll_off_mode(&mut self, mode: RollOffMode) {
        self.roll_off_mode = mode;
    }

    /// `RollOffMinDistance`.
    #[must_use]
    pub const fn roll_off_min_distance(&self) -> f32 {
        self.roll_off_min_distance
    }

    /// Writes `RollOffMinDistance`; negative values clamp to 0 and NaN is
    /// rejected.
    pub fn set_roll_off_min_distance(&mut self, distance: f32) -> AudioResult<()> {
        self.roll_off_min_distance = crate::error::clamp_checked(distance, 0.0, f32::MAX)?;
        Ok(())
    }

    /// `RollOffMaxDistance`.
    #[must_use]
    pub const fn roll_off_max_distance(&self) -> f32 {
        self.roll_off_max_distance
    }

    /// Writes `RollOffMaxDistance`; negative values clamp to 0 and NaN is
    /// rejected.
    pub fn set_roll_off_max_distance(&mut self, distance: f32) -> AudioResult<()> {
        self.roll_off_max_distance = crate::error::clamp_checked(distance, 0.0, f32::MAX)?;
        Ok(())
    }

    /// The current legacy rolloff gain for `distance`, using `scale` from
    /// `SoundService.RolloffScale`.
    #[must_use]
    pub fn roll_off_gain(&self, distance: f32, scale: f32) -> f32 {
        legacy_rolloff_gain(
            self.roll_off_mode,
            self.roll_off_min_distance,
            self.roll_off_max_distance,
            distance,
            scale,
        )
    }

    /// `Play()`. No-op when already playing.
    pub fn play(&mut self) {
        if self.playing {
            return;
        }
        self.playing = true;
        self.position = self.play_start();
        self.events.push(SoundEvent::Played {
            sound_id: self.sound_id.clone(),
        });
    }

    /// The position `Play()` starts from: the last script-assigned
    /// `TimePosition`, at least the effective playback start, and bounded by
    /// the effective playback end.
    fn play_start(&self) -> f64 {
        let scripted = self.scripted_position.unwrap_or(0.0);
        if self.time_length <= 0.0 {
            // The asset is still loading: keep the requested position until
            // its duration is known.
            return scripted.max(0.0);
        }
        let (start, end) = self.effective_playback_range();
        scripted.clamp(start, end)
    }

    /// `Stop()`. Resets the position and the loop counter; fires `Stopped`
    /// only when the sound was playing.
    pub fn stop(&mut self) {
        if self.playing {
            self.events.push(SoundEvent::Stopped {
                sound_id: self.sound_id.clone(),
            });
        }
        self.playing = false;
        self.position = 0.0;
        self.loop_count = 0;
    }

    /// `Pause()`. No-op when not playing.
    pub fn pause(&mut self) {
        if !self.playing {
            return;
        }
        self.playing = false;
        self.events.push(SoundEvent::Paused {
            sound_id: self.sound_id.clone(),
        });
    }

    /// `Resume()`. No-op when already playing.
    pub fn resume(&mut self) {
        if self.playing {
            return;
        }
        self.playing = true;
        self.events.push(SoundEvent::Resumed {
            sound_id: self.sound_id.clone(),
        });
    }

    /// Writes `Playing` directly. No event fires and the position is kept.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    /// Writes `TimePosition`, seeking the live playhead and remembering the
    /// value as the scripted seek position.
    ///
    /// Negative values clamp to 0 and NaN is rejected, leaving the previous
    /// position in place.
    pub fn set_time_position(&mut self, position: f64) -> AudioResult<()> {
        if position.is_nan() {
            return Err(AudioError::NotANumber);
        }
        let position = position.max(0.0);
        self.position = position;
        self.scripted_position = Some(position);
        Ok(())
    }

    /// The last script-assigned `TimePosition`, which `Play()` uses.
    #[must_use]
    pub const fn scripted_time_position(&self) -> Option<f64> {
        self.scripted_position
    }

    /// The loop count since the last `Stop()`.
    #[must_use]
    pub const fn loop_count(&self) -> u64 {
        self.loop_count
    }

    /// The effective playback range `[start, end]` after region clamping.
    #[must_use]
    pub fn effective_playback_range(&self) -> (f64, f64) {
        let length = self.time_length;
        if !self.regions_enabled || self.playback_region.min() == self.playback_region.max() {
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

    /// The effective loop window `[start, end]`.
    #[must_use]
    pub fn effective_loop_range(&self) -> (f64, f64) {
        let (start, end) = self.effective_playback_range();
        if !self.regions_enabled || self.loop_region.min() == self.loop_region.max() {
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

    /// Advances the mixer by `dt` seconds of processed output.
    ///
    /// While playing, the playhead moves by `PlaybackSpeed * dt` asset
    /// seconds. A looped sound wraps at its loop end and queues `DidLoop`; a
    /// non-looped sound completes at its playback end, resets the position to
    /// 0 and queues `Ended`. An unloaded sound holds its position and does not
    /// end.
    pub fn advance(&mut self, dt: f64) {
        if !self.playing || !self.is_loaded || self.time_length <= 0.0 {
            return;
        }
        if !dt.is_finite() || dt <= 0.0 || self.playback_speed <= 0.0 {
            return;
        }
        let step = self.playback_speed * dt;
        let (_, end) = self.effective_playback_range();
        let (loop_start, loop_end) = self.effective_loop_range();
        self.position += step;
        if self.looped && loop_end > loop_start {
            if self.position >= loop_end {
                let length = loop_end - loop_start;
                let overflow = self.position - loop_end;
                let (wraps, remainder) = if overflow.is_finite() {
                    ((overflow / length).floor() as u64 + 1, overflow % length)
                } else {
                    (MAX_LOOP_EVENTS_PER_ADVANCE, 0.0)
                };
                self.position = loop_start + remainder;
                let first = self.loop_count.saturating_add(1);
                self.loop_count = self.loop_count.saturating_add(wraps);
                if wraps <= MAX_LOOP_EVENTS_PER_ADVANCE {
                    for count in first..=self.loop_count {
                        self.events.push(SoundEvent::DidLoop {
                            sound_id: self.sound_id.clone(),
                            count,
                        });
                    }
                } else {
                    self.events.push(SoundEvent::DidLoop {
                        sound_id: self.sound_id.clone(),
                        count: self.loop_count,
                    });
                }
            }
        } else if self.position >= end {
            self.playing = false;
            self.position = 0.0;
            self.events.push(SoundEvent::Ended {
                sound_id: self.sound_id.clone(),
            });
        }
    }

    /// The audible pitch multiplier: `PlaybackSpeed * doppler`.
    #[must_use]
    pub fn pitch_multiplier(&self, doppler: f32) -> f64 {
        self.playback_speed * f64::from(doppler)
    }

    /// The events queued since the last drain, in emission order.
    #[must_use]
    pub fn events(&self) -> &[SoundEvent] {
        &self.events
    }

    /// Removes and returns every queued event.
    pub fn take_events(&mut self) -> Vec<SoundEvent> {
        std::mem::take(&mut self.events)
    }

    /// Stops the sound without an event and without changing the position.
    ///
    /// This is the `Destroy()` transition; the instance's events can no longer
    /// be observed.
    pub fn destroy(&mut self) {
        self.playing = false;
        self.events.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded_sound() -> Sound {
        let mut sound = Sound::new(1);
        sound.set_sound_id("rbxassetid://1");
        sound.on_loaded(10.0);
        sound.take_events();
        sound
    }

    fn events(sound: &mut Sound) -> Vec<SoundEvent> {
        sound.take_events()
    }

    fn played() -> SoundEvent {
        SoundEvent::Played {
            sound_id: "rbxassetid://1".into(),
        }
    }

    fn did_loop(count: u64) -> SoundEvent {
        SoundEvent::DidLoop {
            sound_id: "rbxassetid://1".into(),
            count,
        }
    }

    fn ended() -> SoundEvent {
        SoundEvent::Ended {
            sound_id: "rbxassetid://1".into(),
        }
    }

    #[test]
    fn t4_playback_state_and_events() {
        let mut sound = loaded_sound();
        assert!(!sound.is_playing());
        assert!(sound.is_paused());
        assert_eq!(sound.time_position(), 0.0);
        assert!(sound.take_events().is_empty());

        sound.play();
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(events(&mut sound), [played()]);

        sound.advance(3.0);
        assert_eq!(sound.time_position(), 3.0);
        assert!(events(&mut sound).is_empty());

        sound.pause();
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 3.0);
        assert_eq!(
            events(&mut sound),
            [SoundEvent::Paused {
                sound_id: "rbxassetid://1".into()
            }]
        );

        sound.pause();
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 3.0);
        assert!(events(&mut sound).is_empty());

        sound.resume();
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 3.0);
        assert_eq!(
            events(&mut sound),
            [SoundEvent::Resumed {
                sound_id: "rbxassetid://1".into()
            }]
        );

        sound.resume();
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 3.0);
        assert!(events(&mut sound).is_empty());

        sound.advance(1.0);
        assert_eq!(sound.time_position(), 4.0);

        sound.set_playing(false);
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 4.0);
        assert!(events(&mut sound).is_empty());

        sound.set_playing(true);
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 4.0);
        assert!(events(&mut sound).is_empty());

        sound.set_time_position(7.0).unwrap();
        assert_eq!(sound.time_position(), 7.0);
        assert!(events(&mut sound).is_empty());

        sound.stop();
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(
            events(&mut sound),
            [SoundEvent::Stopped {
                sound_id: "rbxassetid://1".into()
            }]
        );

        sound.play();
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 7.0);
        assert_eq!(events(&mut sound), [played()]);

        sound.advance(3.0);
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(events(&mut sound), [ended()]);

        sound.play();
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 7.0);
        assert_eq!(events(&mut sound), [played()]);
    }

    #[test]
    fn t4_destroy_is_silent() {
        let mut sound = loaded_sound();
        sound.play();
        sound.advance(3.0);
        let _ = sound.take_events();
        sound.destroy();
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 3.0);
        sound.advance(10.0);
        assert!(sound.take_events().is_empty());
    }

    #[test]
    fn t5_looping_and_regions() {
        let mut sound = loaded_sound();
        sound.set_playback_regions_enabled(true);
        sound.set_playback_region(2.0, 6.0).unwrap();
        sound.set_loop_region(4.0, 5.0).unwrap();
        sound.set_looped(true);

        sound.play();
        assert_eq!(sound.time_position(), 2.0);
        assert_eq!(events(&mut sound), [played()]);

        sound.advance(2.0);
        assert_eq!(sound.time_position(), 4.0);
        assert!(events(&mut sound).is_empty());

        sound.advance(1.0);
        assert_eq!(sound.time_position(), 4.0);
        assert_eq!(events(&mut sound), [did_loop(1)]);

        sound.advance(1.0);
        assert_eq!(sound.time_position(), 4.0);
        assert_eq!(events(&mut sound), [did_loop(2)]);

        sound.stop();
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(
            events(&mut sound),
            [SoundEvent::Stopped {
                sound_id: "rbxassetid://1".into()
            }]
        );

        sound.play();
        assert_eq!(sound.time_position(), 2.0);
        assert_eq!(events(&mut sound), [played()]);

        sound.advance(3.0);
        assert_eq!(sound.time_position(), 4.0);
        assert_eq!(events(&mut sound), [did_loop(1)]);
    }

    #[test]
    fn t5_non_looped_region_ends_without_did_loop() {
        let mut sound = loaded_sound();
        sound.set_playback_regions_enabled(true);
        sound.set_playback_region(2.0, 6.0).unwrap();
        sound.play();
        let _ = sound.take_events();
        sound.advance(4.0);
        assert!(!sound.is_playing());
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(events(&mut sound), [ended()]);
    }

    #[test]
    fn t5_region_clamping() {
        let length = 10.0;
        let cases = [
            ((2.0, 6.0), (0.0, 4.0), (2.0, 6.0), (2.0, 4.0)),
            ((2.0, 6.0), (1.0, 9.0), (2.0, 6.0), (2.0, 6.0)),
            ((2.0, 6.0), (3.0, 3.0), (2.0, 6.0), (2.0, 6.0)),
            ((3.0, 3.0), (0.0, 0.0), (0.0, 10.0), (0.0, 10.0)),
            ((-5.0, 4.0), (2.0, 3.0), (0.0, 4.0), (2.0, 3.0)),
            ((8.0, 20.0), (0.0, 0.0), (8.0, 10.0), (8.0, 10.0)),
        ];
        for ((play_min, play_max), (loop_min, loop_max), playback, loop_window) in cases {
            let mut sound = Sound::new(7);
            sound.set_sound_id("x");
            sound.on_loaded(length);
            sound.set_playback_regions_enabled(true);
            sound.set_playback_region(play_min, play_max).unwrap();
            sound.set_loop_region(loop_min, loop_max).unwrap();
            assert_eq!(
                sound.effective_playback_range(),
                playback,
                "{play_min}..{play_max}"
            );
            assert_eq!(
                sound.effective_loop_range(),
                loop_window,
                "{loop_min}..{loop_max}"
            );
        }
    }

    #[test]
    fn t5_invalid_playback_region_is_rejected() {
        let mut sound = loaded_sound();
        sound.set_playback_region(2.0, 6.0).unwrap();
        assert_eq!(
            sound.set_playback_region(6.0, 2.0),
            Err(AudioError::InvalidRange)
        );
        assert_eq!(
            sound.playback_region(),
            TimeRange::try_new(2.0, 6.0).unwrap()
        );
    }

    #[test]
    fn t12_looping_region_wraps_and_never_ends() {
        let mut sound = Sound::new(1);
        sound.set_sound_id("sound");
        sound.on_loaded(10.0);
        sound.take_events();
        sound.set_looped(true);
        sound.set_playback_regions_enabled(true);
        sound.set_playback_region(2.0, 4.0).unwrap();
        sound.set_loop_region(2.0, 4.0).unwrap();
        sound.play();
        sound.take_events();
        sound.advance(1.0);
        assert_eq!(sound.time_position(), 3.0);
        sound.advance(1.0);
        assert_eq!(sound.time_position(), 2.0);
        assert_eq!(
            events(&mut sound),
            [SoundEvent::DidLoop {
                sound_id: "sound".into(),
                count: 1
            }]
        );
        sound.advance(10.0);
        assert!(sound.is_playing());
        let seen = sound.take_events();
        assert!(
            !seen
                .iter()
                .any(|event| matches!(event, SoundEvent::Ended { .. }))
        );
    }

    #[test]
    fn t12_speed_zero_never_advances_or_ends() {
        let mut sound = loaded_sound();
        sound.set_playback_speed(0.0).unwrap();
        sound.play();
        sound.advance(100.0);
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 0.0);
        assert!(
            sound
                .take_events()
                .iter()
                .all(|event| !matches!(event, SoundEvent::Ended { .. }))
        );
    }

    #[test]
    fn t14_sound_clamping() {
        let mut sound = Sound::new(1);
        sound.set_volume(12.0).unwrap();
        assert_eq!(sound.volume(), 10.0);
        sound.set_volume(-1.0).unwrap();
        assert_eq!(sound.volume(), 0.0);
        sound.set_playback_speed(25.0).unwrap();
        assert_eq!(sound.playback_speed(), 20.0);
        sound.set_playback_speed(-1.0).unwrap();
        assert_eq!(sound.playback_speed(), 0.0);
        sound.set_time_position(-4.0).unwrap();
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(
            sound.set_time_position(f64::NAN),
            Err(AudioError::NotANumber)
        );
        assert_eq!(sound.time_position(), 0.0);
        assert_eq!(sound.set_volume(f32::NAN), Err(AudioError::NotANumber));
        assert_eq!(sound.volume(), 0.0);
    }

    #[test]
    fn t6_doppler_does_not_change_the_position_clock() {
        let mut sound = loaded_sound();
        sound.play();
        sound.take_events();
        sound.advance(2.0);
        assert_eq!(sound.time_position(), 2.0);
        // The audible pitch multiplier carries the Doppler factor, but the
        // playhead advanced at PlaybackSpeed alone.
        let mut fast = loaded_sound();
        fast.set_playback_speed(2.0).unwrap();
        let doppler = crate::math::doppler_factor(
            crate::math::SPEED_OF_SOUND_METRES_PER_SECOND,
            1.0,
            0.0,
            34.3,
        );
        assert!((fast.pitch_multiplier(doppler) - 2.0 * doppler as f64).abs() < 1e-9);
        fast.play();
        fast.advance(2.0);
        assert_eq!(fast.time_position(), 4.0);
    }

    #[test]
    fn unloaded_play_is_silent_but_playing() {
        let mut sound = Sound::new(3);
        sound.set_sound_id("asset");
        sound.play();
        assert!(sound.is_playing());
        sound.advance(5.0);
        assert!(sound.is_playing());
        assert_eq!(sound.time_position(), 0.0);
        sound.take_events();
        sound.on_loaded(5.0);
        assert_eq!(sound.time_length(), 5.0);
        assert_eq!(
            sound.events(),
            [SoundEvent::Loaded {
                sound_id: "asset".into()
            }]
        );
    }

    #[test]
    fn play_while_loading_keeps_the_requested_position() {
        let mut sound = Sound::new(4);
        sound.set_sound_id("asset");
        sound.set_time_position(3.0).unwrap();
        sound.play();
        assert_eq!(sound.time_position(), 3.0);
        sound.advance(1.0);
        assert_eq!(sound.time_position(), 3.0);
        sound.on_loaded(10.0);
        sound.advance(1.0);
        assert_eq!(sound.time_position(), 4.0);
    }
}
