//! Translation from winit events to the engine's host input vocabulary.
//!
//! The window backend owns DPI scaling and coordinate conversion: `rbx-input`
//! expects client-area pixels after the host's scale factor, with a top-left
//! origin and Y pointing down (`docs/spec/input.md` §3.1.1). This module is the
//! only place platform events are read; it never touches the engine, so the
//! mapping is unit-testable with synthetic events.
//!
//! Dropped events keep the rest of the stream intact: keys without a
//! script-visible physical position, mouse buttons beyond the middle one,
//! horizontal wheel motion and IME pre-edit text are all ignored by design.

use rbx_input::{HostButtonState, HostEvent, HostKey, HostMouseButton, HostTouchPhase};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

/// Pixel scroll distance that counts as one wheel notch for touchpads.
///
/// Line-based devices already report notches through
/// [`MouseScrollDelta::LineDelta`]; this constant converts the pixel-precise
/// deltas of a touchpad into the same unit. It is a rustblox choice, recorded
/// in `docs/spec/player-play.md`.
pub const PIXELS_PER_WHEEL_NOTCH: f32 = 100.0;

/// Converts one winit window event into a host input event.
///
/// Returns `None` for events the input stream ignores. Pointer motion is
/// converted from physical to logical client pixels using the translator's
/// current scale factor, and its relative delta is measured from the previous
/// reported position. Leaving the window resets that position so re-entry does
/// not report a jump.
#[derive(Debug, Clone)]
pub struct InputTranslator {
    scale_factor: f64,
    cursor: Option<(f32, f32)>,
    /// A physical position the window itself warped to, whose `CursorMoved`
    /// echo must not become relative motion.
    expected_warp: Option<(f64, f64)>,
}

impl InputTranslator {
    /// Creates a translator for a window with the given scale factor.
    ///
    /// A non-finite or non-positive scale factor is replaced with `1.0`.
    pub fn new(scale_factor: f64) -> Self {
        Self {
            scale_factor: sanitize_scale_factor(scale_factor),
            cursor: None,
            expected_warp: None,
        }
    }

    /// The scale factor applied to pointer coordinates.
    pub fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// Updates the scale factor after a DPI change.
    ///
    /// The remembered cursor position is cleared: logical coordinates are in
    /// a new pixel space, so the next move must not report a DPI-induced jump
    /// as relative motion.
    pub fn set_scale_factor(&mut self, scale_factor: f64) {
        self.scale_factor = sanitize_scale_factor(scale_factor);
        self.cursor = None;
        self.expected_warp = None;
    }

    /// Records a programmatic cursor warp.
    ///
    /// The matching `CursorMoved` echo is swallowed so a locked pointer does
    /// not report the recentre as camera motion.
    pub fn expect_warp(&mut self, position: PhysicalPosition<f64>) {
        self.expected_warp = Some((position.x, position.y));
        let logical = position.to_logical::<f32>(self.scale_factor);
        self.cursor = Some((logical.x, logical.y));
    }

    /// Translates one window event.
    pub fn translate(&mut self, event: &WindowEvent) -> Option<HostEvent> {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                key_event(event.physical_key, event.state, event.repeat)
            }
            WindowEvent::Ime(Ime::Commit(text)) => Some(HostEvent::Text { text: text.clone() }),
            WindowEvent::CursorMoved { position, .. } => {
                if self.is_warp_echo(*position) {
                    None
                } else {
                    Some(self.cursor_moved(*position))
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                None
            }
            WindowEvent::MouseInput { state, button, .. } => mouse_button_event(*button, *state),
            WindowEvent::MouseWheel { delta, .. } => wheel_event(*delta),
            WindowEvent::Focused(focused) => Some(HostEvent::WindowFocus { focused: *focused }),
            WindowEvent::Touch(touch) => {
                let phase = match touch.phase {
                    winit::event::TouchPhase::Started => HostTouchPhase::Start,
                    winit::event::TouchPhase::Moved => HostTouchPhase::Move,
                    winit::event::TouchPhase::Ended => HostTouchPhase::End,
                    winit::event::TouchPhase::Cancelled => HostTouchPhase::Cancel,
                };
                let logical = touch.location.to_logical::<f32>(self.scale_factor);
                Some(HostEvent::Touch {
                    id: touch.id,
                    phase,
                    x: logical.x,
                    y: logical.y,
                })
            }
            _ => None,
        }
    }

    /// Consumes the `CursorMoved` echo of a programmatic warp.
    ///
    /// The remembered cursor is updated to the warp target so the next real
    /// motion measures its delta from the recentred position.
    fn is_warp_echo(&mut self, position: PhysicalPosition<f64>) -> bool {
        let Some((x, y)) = self.expected_warp.take() else {
            return false;
        };
        if (position.x - x).abs() > 1.0 || (position.y - y).abs() > 1.0 {
            return false;
        }
        let logical = position.to_logical::<f32>(self.scale_factor);
        self.cursor = Some((logical.x, logical.y));
        true
    }

    /// Converts a physical cursor position and advances the relative delta.
    fn cursor_moved(&mut self, position: PhysicalPosition<f64>) -> HostEvent {
        let logical = position.to_logical::<f32>(self.scale_factor);
        let (dx, dy) = match self.cursor {
            Some((previous_x, previous_y)) => (logical.x - previous_x, logical.y - previous_y),
            None => (0.0, 0.0),
        };
        self.cursor = Some((logical.x, logical.y));
        HostEvent::CursorMove {
            x: logical.x,
            y: logical.y,
            dx,
            dy,
        }
    }
}

/// Maps a physical key position to the host input vocabulary.
///
/// The names follow the W3C physical-key names. winit names the operating
/// system's Meta keys `SuperLeft`/`SuperRight`; those become
/// [`HostKey::MetaLeft`]/[`HostKey::MetaRight`]. Keys with no script-visible
/// position (media, browser, language, function keys above `F24`, and anything
/// winit could not identify) are dropped.
pub fn host_key(code: KeyCode) -> Option<HostKey> {
    use HostKey as H;
    use winit::keyboard::KeyCode as K;
    Some(match code {
        K::Backquote => H::Backquote,
        K::Backslash => H::Backslash,
        K::BracketLeft => H::BracketLeft,
        K::BracketRight => H::BracketRight,
        K::Comma => H::Comma,
        K::Digit0 => H::Digit0,
        K::Digit1 => H::Digit1,
        K::Digit2 => H::Digit2,
        K::Digit3 => H::Digit3,
        K::Digit4 => H::Digit4,
        K::Digit5 => H::Digit5,
        K::Digit6 => H::Digit6,
        K::Digit7 => H::Digit7,
        K::Digit8 => H::Digit8,
        K::Digit9 => H::Digit9,
        K::Equal => H::Equal,
        K::IntlBackslash => H::IntlBackslash,
        K::IntlRo => H::IntlRo,
        K::IntlYen => H::IntlYen,
        K::KeyA => H::KeyA,
        K::KeyB => H::KeyB,
        K::KeyC => H::KeyC,
        K::KeyD => H::KeyD,
        K::KeyE => H::KeyE,
        K::KeyF => H::KeyF,
        K::KeyG => H::KeyG,
        K::KeyH => H::KeyH,
        K::KeyI => H::KeyI,
        K::KeyJ => H::KeyJ,
        K::KeyK => H::KeyK,
        K::KeyL => H::KeyL,
        K::KeyM => H::KeyM,
        K::KeyN => H::KeyN,
        K::KeyO => H::KeyO,
        K::KeyP => H::KeyP,
        K::KeyQ => H::KeyQ,
        K::KeyR => H::KeyR,
        K::KeyS => H::KeyS,
        K::KeyT => H::KeyT,
        K::KeyU => H::KeyU,
        K::KeyV => H::KeyV,
        K::KeyW => H::KeyW,
        K::KeyX => H::KeyX,
        K::KeyY => H::KeyY,
        K::KeyZ => H::KeyZ,
        K::Minus => H::Minus,
        K::Period => H::Period,
        K::Quote => H::Quote,
        K::Semicolon => H::Semicolon,
        K::Slash => H::Slash,
        K::AltLeft => H::AltLeft,
        K::AltRight => H::AltRight,
        K::Backspace => H::Backspace,
        K::CapsLock => H::CapsLock,
        K::ContextMenu => H::ContextMenu,
        K::ControlLeft => H::ControlLeft,
        K::ControlRight => H::ControlRight,
        K::Enter => H::Enter,
        K::SuperLeft => H::MetaLeft,
        K::SuperRight => H::MetaRight,
        K::ShiftLeft => H::ShiftLeft,
        K::ShiftRight => H::ShiftRight,
        K::Space => H::Space,
        K::KanaMode => H::Lang1,
        K::Lang1 => H::Lang1,
        K::Lang2 => H::Lang2,
        K::Lang3 => H::Lang3,
        K::Lang4 => H::Lang4,
        K::Lang5 => H::Lang5,
        K::Delete => H::Delete,
        K::End => H::End,
        K::Help => H::Help,
        K::Home => H::Home,
        K::Insert => H::Insert,
        K::PageDown => H::PageDown,
        K::PageUp => H::PageUp,
        K::ArrowDown => H::ArrowDown,
        K::ArrowLeft => H::ArrowLeft,
        K::ArrowRight => H::ArrowRight,
        K::ArrowUp => H::ArrowUp,
        K::NumLock => H::NumLock,
        K::Numpad0 => H::Numpad0,
        K::Numpad1 => H::Numpad1,
        K::Numpad2 => H::Numpad2,
        K::Numpad3 => H::Numpad3,
        K::Numpad4 => H::Numpad4,
        K::Numpad5 => H::Numpad5,
        K::Numpad6 => H::Numpad6,
        K::Numpad7 => H::Numpad7,
        K::Numpad8 => H::Numpad8,
        K::Numpad9 => H::Numpad9,
        K::NumpadAdd => H::NumpadAdd,
        K::NumpadDecimal => H::NumpadDecimal,
        K::NumpadDivide => H::NumpadDivide,
        K::NumpadEnter => H::NumpadEnter,
        K::NumpadEqual => H::NumpadEqual,
        K::NumpadMultiply | K::NumpadStar => H::NumpadMultiply,
        K::NumpadSubtract => H::NumpadSubtract,
        K::Pause => H::Pause,
        K::PrintScreen => H::PrintScreen,
        K::ScrollLock => H::ScrollLock,
        K::Escape => H::Escape,
        K::Tab => H::Tab,
        K::F1 => H::F1,
        K::F2 => H::F2,
        K::F3 => H::F3,
        K::F4 => H::F4,
        K::F5 => H::F5,
        K::F6 => H::F6,
        K::F7 => H::F7,
        K::F8 => H::F8,
        K::F9 => H::F9,
        K::F10 => H::F10,
        K::F11 => H::F11,
        K::F12 => H::F12,
        K::F13 => H::F13,
        K::F14 => H::F14,
        K::F15 => H::F15,
        K::F16 => H::F16,
        K::F17 => H::F17,
        K::F18 => H::F18,
        K::F19 => H::F19,
        K::F20 => H::F20,
        K::F21 => H::F21,
        K::F22 => H::F22,
        K::F23 => H::F23,
        K::F24 => H::F24,
        K::Power => H::Power,
        K::MediaPlayPause => H::MediaPlayPause,
        K::MediaTrackNext => H::MediaTrackNext,
        K::MediaTrackPrevious => H::MediaTrackPrevious,
        K::MediaStop => H::MediaStop,
        K::MediaSelect => H::LaunchMediaPlayer,
        K::BrowserBack => H::BrowserBack,
        K::BrowserForward => H::BrowserForward,
        K::BrowserRefresh => H::BrowserRefresh,
        K::BrowserHome => H::BrowserHome,
        K::LaunchMail => H::LaunchMail,
        K::LaunchApp1 => H::LaunchApp1,
        K::LaunchApp2 => H::LaunchApp2,
        _ => return None,
    })
}

/// Translates a physical key transition.
pub fn key_event(physical: PhysicalKey, state: ElementState, repeat: bool) -> Option<HostEvent> {
    let PhysicalKey::Code(code) = physical else {
        return None;
    };
    let physical = host_key(code)?;
    Some(HostEvent::Key {
        physical,
        state: button_state(state),
        repeat,
    })
}

/// Translates a mouse button transition, dropping the extra buttons.
pub fn mouse_button_event(button: MouseButton, state: ElementState) -> Option<HostEvent> {
    let button = match button {
        MouseButton::Left => HostMouseButton::Left,
        MouseButton::Right => HostMouseButton::Right,
        MouseButton::Middle => HostMouseButton::Middle,
        MouseButton::Back | MouseButton::Forward | MouseButton::Other(_) => return None,
    };
    Some(HostEvent::MouseButton {
        button,
        state: button_state(state),
    })
}

/// Translates vertical wheel motion into notches.
///
/// `rbx-input` counts a positive notch as forward, away from the user, which
/// is also winit's positive vertical direction for both line and pixel deltas.
/// Horizontal motion is dropped because the host vocabulary has no horizontal
/// wheel event.
pub fn wheel_event(delta: MouseScrollDelta) -> Option<HostEvent> {
    let notches = match delta {
        MouseScrollDelta::LineDelta(_, lines) => lines,
        MouseScrollDelta::PixelDelta(position) => (position.y as f32) / PIXELS_PER_WHEEL_NOTCH,
    };
    if !notches.is_finite() || notches == 0.0 {
        return None;
    }
    Some(HostEvent::Wheel { notches })
}

/// Maps a winit press state onto the host press state.
fn button_state(state: ElementState) -> HostButtonState {
    match state {
        ElementState::Pressed => HostButtonState::Down,
        ElementState::Released => HostButtonState::Up,
    }
}

/// Clamps a scale factor into a usable positive, finite value.
fn sanitize_scale_factor(scale_factor: f64) -> f64 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InputTranslator, PIXELS_PER_WHEEL_NOTCH, host_key, key_event, mouse_button_event,
        wheel_event,
    };
    use rbx_input::{HostButtonState, HostEvent, HostKey, HostMouseButton, HostTouchPhase};
    use winit::dpi::PhysicalPosition;
    use winit::event::{
        DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
    };
    use winit::keyboard::{KeyCode, PhysicalKey};

    fn key(code: KeyCode, state: ElementState, repeat: bool) -> Option<HostEvent> {
        key_event(PhysicalKey::Code(code), state, repeat)
    }

    #[test]
    fn physical_keys_map_with_press_state() {
        assert_eq!(
            key(KeyCode::KeyW, ElementState::Pressed, false),
            Some(HostEvent::Key {
                physical: HostKey::KeyW,
                state: HostButtonState::Down,
                repeat: false,
            })
        );
        assert_eq!(
            key(KeyCode::KeyW, ElementState::Released, false),
            Some(HostEvent::Key {
                physical: HostKey::KeyW,
                state: HostButtonState::Up,
                repeat: false,
            })
        );
        assert_eq!(
            key(KeyCode::F5, ElementState::Pressed, true),
            Some(HostEvent::Key {
                physical: HostKey::F5,
                state: HostButtonState::Down,
                repeat: true,
            })
        );
    }

    #[test]
    fn the_operating_system_meta_keys_become_meta() {
        // winit names the W3C MetaLeft/MetaRight positions SuperLeft/SuperRight.
        assert_eq!(host_key(KeyCode::SuperLeft), Some(HostKey::MetaLeft));
        assert_eq!(host_key(KeyCode::SuperRight), Some(HostKey::MetaRight));
        assert_eq!(host_key(KeyCode::KanaMode), Some(HostKey::Lang1));
        assert_eq!(host_key(KeyCode::NumpadStar), Some(HostKey::NumpadMultiply));
        assert_eq!(
            host_key(KeyCode::MediaSelect),
            Some(HostKey::LaunchMediaPlayer)
        );
    }

    #[test]
    fn keys_without_a_physical_position_are_dropped() {
        assert_eq!(host_key(KeyCode::F25), None);
        assert_eq!(host_key(KeyCode::AudioVolumeUp), None);
        assert_eq!(host_key(KeyCode::Convert), None);
        assert_eq!(host_key(KeyCode::NumpadComma), None);
        assert_eq!(
            key_event(
                PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified),
                ElementState::Pressed,
                false,
            ),
            None
        );
    }

    #[test]
    fn mouse_buttons_map_and_extra_buttons_are_dropped() {
        assert_eq!(
            mouse_button_event(MouseButton::Left, ElementState::Pressed),
            Some(HostEvent::MouseButton {
                button: HostMouseButton::Left,
                state: HostButtonState::Down,
            })
        );
        assert_eq!(
            mouse_button_event(MouseButton::Right, ElementState::Released),
            Some(HostEvent::MouseButton {
                button: HostMouseButton::Right,
                state: HostButtonState::Up,
            })
        );
        assert_eq!(
            mouse_button_event(MouseButton::Middle, ElementState::Pressed),
            Some(HostEvent::MouseButton {
                button: HostMouseButton::Middle,
                state: HostButtonState::Down,
            })
        );
        assert_eq!(
            mouse_button_event(MouseButton::Back, ElementState::Pressed),
            None
        );
        assert_eq!(
            mouse_button_event(MouseButton::Other(7), ElementState::Pressed),
            None
        );
    }

    #[test]
    fn wheel_lines_are_notches_and_pixels_convert() {
        assert_eq!(
            wheel_event(MouseScrollDelta::LineDelta(0.0, 2.0)),
            Some(HostEvent::Wheel { notches: 2.0 })
        );
        assert_eq!(
            wheel_event(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
                0.0,
                f64::from(PIXELS_PER_WHEEL_NOTCH),
            ))),
            Some(HostEvent::Wheel { notches: 1.0 })
        );
        assert_eq!(wheel_event(MouseScrollDelta::LineDelta(3.0, 0.0)), None);
        assert_eq!(wheel_event(MouseScrollDelta::LineDelta(0.0, 0.0)), None);
    }

    #[test]
    fn touch_contacts_translate_to_host_events() {
        use winit::event::Touch;

        let mut translator = InputTranslator::new(2.0);
        let mut touch = |phase, x, y, id| {
            translator.translate(&WindowEvent::Touch(Touch {
                device_id: DeviceId::dummy(),
                phase,
                location: PhysicalPosition::new(x, y),
                force: None,
                id,
            }))
        };
        assert_eq!(
            touch(TouchPhase::Started, 100.0, 60.0, 7),
            Some(HostEvent::Touch {
                id: 7,
                phase: HostTouchPhase::Start,
                x: 50.0,
                y: 30.0,
            })
        );
        assert_eq!(
            touch(TouchPhase::Moved, 120.0, 80.0, 7),
            Some(HostEvent::Touch {
                id: 7,
                phase: HostTouchPhase::Move,
                x: 60.0,
                y: 40.0,
            })
        );
        assert_eq!(
            touch(TouchPhase::Cancelled, 120.0, 80.0, 7),
            Some(HostEvent::Touch {
                id: 7,
                phase: HostTouchPhase::Cancel,
                x: 60.0,
                y: 40.0,
            })
        );
    }

    #[test]
    fn a_window_event_stream_translates_focus_mouse_and_wheel() {
        let mut translator = InputTranslator::new(1.0);
        let device = DeviceId::dummy();
        assert_eq!(
            translator.translate(&WindowEvent::Focused(true)),
            Some(HostEvent::WindowFocus { focused: true })
        );
        assert_eq!(
            translator.translate(&WindowEvent::MouseInput {
                device_id: device,
                state: ElementState::Pressed,
                button: MouseButton::Left,
            }),
            Some(HostEvent::MouseButton {
                button: HostMouseButton::Left,
                state: HostButtonState::Down,
            })
        );
        assert_eq!(
            translator.translate(&WindowEvent::MouseWheel {
                device_id: device,
                delta: MouseScrollDelta::LineDelta(0.0, -1.0),
                phase: TouchPhase::Moved,
            }),
            Some(HostEvent::Wheel { notches: -1.0 })
        );
    }

    #[test]
    fn cursor_motion_is_logical_and_tracks_a_relative_delta() {
        let mut translator = InputTranslator::new(2.0);
        assert_eq!(
            translator.translate(&WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: PhysicalPosition::new(100.0, 60.0),
            }),
            Some(HostEvent::CursorMove {
                x: 50.0,
                y: 30.0,
                dx: 0.0,
                dy: 0.0,
            })
        );
        assert_eq!(
            translator.translate(&WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: PhysicalPosition::new(120.0, 80.0),
            }),
            Some(HostEvent::CursorMove {
                x: 60.0,
                y: 40.0,
                dx: 10.0,
                dy: 10.0,
            })
        );
        // Leaving the window clears the previous position; re-entry does not
        // report the jump as a delta.
        assert_eq!(
            translator.translate(&WindowEvent::CursorLeft {
                device_id: DeviceId::dummy(),
            }),
            None
        );
        assert_eq!(
            translator.translate(&WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: PhysicalPosition::new(400.0, 400.0),
            }),
            Some(HostEvent::CursorMove {
                x: 200.0,
                y: 200.0,
                dx: 0.0,
                dy: 0.0,
            })
        );
    }

    #[test]
    fn a_scale_factor_change_resets_the_relative_cursor() {
        let mut translator = InputTranslator::new(1.0);
        translator.translate(&WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(100.0, 100.0),
        });
        translator.set_scale_factor(2.0);
        assert_eq!(
            translator.translate(&WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: PhysicalPosition::new(220.0, 220.0),
            }),
            Some(HostEvent::CursorMove {
                x: 110.0,
                y: 110.0,
                dx: 0.0,
                dy: 0.0,
            })
        );
    }

    #[test]
    fn a_warp_sets_the_relative_origin_even_without_an_echo() {
        let mut translator = InputTranslator::new(1.0);
        translator.translate(&WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(100.0, 100.0),
        });
        translator.expect_warp(PhysicalPosition::new(400.0, 300.0));
        assert_eq!(
            translator.translate(&WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: PhysicalPosition::new(405.0, 303.0),
            }),
            Some(HostEvent::CursorMove {
                x: 405.0,
                y: 303.0,
                dx: 5.0,
                dy: 3.0,
            })
        );
    }

    #[test]
    fn a_bad_scale_factor_falls_back_to_one() {
        assert_eq!(InputTranslator::new(f64::NAN).scale_factor(), 1.0);
        assert_eq!(InputTranslator::new(0.0).scale_factor(), 1.0);
        assert_eq!(InputTranslator::new(-2.0).scale_factor(), 1.0);
    }
}
