//! Platform-neutral host events and the physical-key mapping.
//!
//! A window backend translates operating-system events into [`HostEvent`]
//! values. The backend is responsible for DPI scaling, coordinate conversion
//! to client pixels and the assignment of gamepad slots; the input subsystem
//! owns everything from this vocabulary onward.
//!
//! Host keys use the W3C `KeyboardEvent.code` physical-key names, which are
//! layout independent. A backend that does not have those names must supply an
//! equivalent stable physical identifier.

/// A physical keyboard position.
///
/// The names follow the W3C `KeyboardEvent.code` values. The mapping to a
/// script-visible [`KeyCode`](crate::KeyCode) is layout independent: an AZERTY
/// key in the QWERTY `Q` position reports `KeyCode.Q`, not the printed
/// character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostKey {
    /// `KeyA`.
    KeyA,
    /// `KeyB`.
    KeyB,
    /// `KeyC`.
    KeyC,
    /// `KeyD`.
    KeyD,
    /// `KeyE`.
    KeyE,
    /// `KeyF`.
    KeyF,
    /// `KeyG`.
    KeyG,
    /// `KeyH`.
    KeyH,
    /// `KeyI`.
    KeyI,
    /// `KeyJ`.
    KeyJ,
    /// `KeyK`.
    KeyK,
    /// `KeyL`.
    KeyL,
    /// `KeyM`.
    KeyM,
    /// `KeyN`.
    KeyN,
    /// `KeyO`.
    KeyO,
    /// `KeyP`.
    KeyP,
    /// `KeyQ`.
    KeyQ,
    /// `KeyR`.
    KeyR,
    /// `KeyS`.
    KeyS,
    /// `KeyT`.
    KeyT,
    /// `KeyU`.
    KeyU,
    /// `KeyV`.
    KeyV,
    /// `KeyW`.
    KeyW,
    /// `KeyX`.
    KeyX,
    /// `KeyY`.
    KeyY,
    /// `KeyZ`.
    KeyZ,
    /// `Digit0`.
    Digit0,
    /// `Digit1`.
    Digit1,
    /// `Digit2`.
    Digit2,
    /// `Digit3`.
    Digit3,
    /// `Digit4`.
    Digit4,
    /// `Digit5`.
    Digit5,
    /// `Digit6`.
    Digit6,
    /// `Digit7`.
    Digit7,
    /// `Digit8`.
    Digit8,
    /// `Digit9`.
    Digit9,
    /// `Backquote`.
    Backquote,
    /// `Minus`.
    Minus,
    /// `Equal`.
    Equal,
    /// `BracketLeft`.
    BracketLeft,
    /// `BracketRight`.
    BracketRight,
    /// `Backslash`.
    Backslash,
    /// `Semicolon`.
    Semicolon,
    /// `Quote`.
    Quote,
    /// `Comma`.
    Comma,
    /// `Period`.
    Period,
    /// `Slash`.
    Slash,
    /// `IntlBackslash`.
    IntlBackslash,
    /// `IntlRo`.
    IntlRo,
    /// `IntlYen`.
    IntlYen,
    /// `Enter`.
    Enter,
    /// `NumpadEnter`.
    NumpadEnter,
    /// `Escape`.
    Escape,
    /// `Backspace`.
    Backspace,
    /// `Tab`.
    Tab,
    /// `Space`.
    Space,
    /// `CapsLock`.
    CapsLock,
    /// `NumLock`.
    NumLock,
    /// `ScrollLock`.
    ScrollLock,
    /// `Pause`.
    Pause,
    /// `Break`.
    Break,
    /// `PrintScreen`.
    PrintScreen,
    /// `SysReq`.
    SysReq,
    /// `ContextMenu`.
    ContextMenu,
    /// `Power`.
    Power,
    /// `Clear`.
    Clear,
    /// `Help`.
    Help,
    /// `Insert`.
    Insert,
    /// `Delete`.
    Delete,
    /// `Home`.
    Home,
    /// `End`.
    End,
    /// `PageUp`.
    PageUp,
    /// `PageDown`.
    PageDown,
    /// `ArrowUp`.
    ArrowUp,
    /// `ArrowDown`.
    ArrowDown,
    /// `ArrowLeft`.
    ArrowLeft,
    /// `ArrowRight`.
    ArrowRight,
    /// `ShiftLeft`.
    ShiftLeft,
    /// `ShiftRight`.
    ShiftRight,
    /// `ControlLeft`.
    ControlLeft,
    /// `ControlRight`.
    ControlRight,
    /// `AltLeft`.
    AltLeft,
    /// `AltRight`.
    AltRight,
    /// `MetaLeft`.
    MetaLeft,
    /// `MetaRight`.
    MetaRight,
    /// `SuperLeft`.
    SuperLeft,
    /// `SuperRight`.
    SuperRight,
    /// `F1`.
    F1,
    /// `F2`.
    F2,
    /// `F3`.
    F3,
    /// `F4`.
    F4,
    /// `F5`.
    F5,
    /// `F6`.
    F6,
    /// `F7`.
    F7,
    /// `F8`.
    F8,
    /// `F9`.
    F9,
    /// `F10`.
    F10,
    /// `F11`.
    F11,
    /// `F12`.
    F12,
    /// `F13`.
    F13,
    /// `F14`.
    F14,
    /// `F15`.
    F15,
    /// `F16`; dropped from the key stream because no `KeyCode` item exists.
    F16,
    /// `F17`; dropped.
    F17,
    /// `F18`; dropped.
    F18,
    /// `F19`; dropped.
    F19,
    /// `F20`; dropped.
    F20,
    /// `F21`; dropped.
    F21,
    /// `F22`; dropped.
    F22,
    /// `F23`; dropped.
    F23,
    /// `F24`; dropped.
    F24,
    /// `Numpad0`.
    Numpad0,
    /// `Numpad1`.
    Numpad1,
    /// `Numpad2`.
    Numpad2,
    /// `Numpad3`.
    Numpad3,
    /// `Numpad4`.
    Numpad4,
    /// `Numpad5`.
    Numpad5,
    /// `Numpad6`.
    Numpad6,
    /// `Numpad7`.
    Numpad7,
    /// `Numpad8`.
    Numpad8,
    /// `Numpad9`.
    Numpad9,
    /// `NumpadDecimal`.
    NumpadDecimal,
    /// `NumpadDivide`.
    NumpadDivide,
    /// `NumpadMultiply`.
    NumpadMultiply,
    /// `NumpadSubtract`.
    NumpadSubtract,
    /// `NumpadAdd`.
    NumpadAdd,
    /// `NumpadEqual`.
    NumpadEqual,
    /// `Lang1`, mapped to `World0`.
    Lang1,
    /// `Lang2`, mapped to `World1`.
    Lang2,
    /// `Lang3`, mapped to `World2`.
    Lang3,
    /// `Lang4`, mapped to `World3`.
    Lang4,
    /// `Lang5`, mapped to `World4`.
    Lang5,
    /// `Intl1`, mapped to `World5`.
    Intl1,
    /// `Intl2`, mapped to `World6`.
    Intl2,
    /// `Intl3`, mapped to `World7`.
    Intl3,
    /// `Intl4`, mapped to `World8`.
    Intl4,
    /// `Intl5`, mapped to `World9`.
    Intl5,
    /// `Intl6`, mapped to `World10`.
    Intl6,
    /// `Intl7`, mapped to `World11`.
    Intl7,
    /// `Intl8`, mapped to `World12`.
    Intl8,
    /// `Intl9`, mapped to `World13`.
    Intl9,
    /// A `WorldN` key supplied directly by the backend, `0..=95`.
    World(u8),
    /// A media key. Dropped because no `KeyCode` item describes it.
    MediaPlayPause,
    /// A media key. Dropped.
    MediaTrackNext,
    /// A media key. Dropped.
    MediaTrackPrevious,
    /// A media key. Dropped.
    MediaStop,
    /// A browser key. Dropped.
    BrowserBack,
    /// A browser key. Dropped.
    BrowserForward,
    /// A browser key. Dropped.
    BrowserRefresh,
    /// A browser key. Dropped.
    BrowserHome,
    /// A launch key. Dropped.
    LaunchMail,
    /// A launch key. Dropped.
    LaunchMediaPlayer,
    /// A launch key. Dropped.
    LaunchApp1,
    /// A launch key. Dropped.
    LaunchApp2,
}

/// The press state of a host key or mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostButtonState {
    /// The physical control went down.
    Down,
    /// The physical control went up.
    Up,
}

/// A host mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostMouseButton {
    /// The primary button.
    Left,
    /// The secondary button.
    Right,
    /// The middle button.
    Middle,
}

/// The phase of a touch contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostTouchPhase {
    /// A new contact started.
    Start,
    /// An existing contact moved.
    Move,
    /// A contact ended normally.
    End,
    /// The operating system cancelled the contact.
    Cancel,
}

/// The standardized gamepad control behind a host button index.
///
/// The mapping is positional, not label based: the south button is `South` on
/// every supported pad, whether the printed label is A, Cross or B.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostGamepadButton {
    /// Button 0: south face button.
    South,
    /// Button 1: east face button.
    East,
    /// Button 2: west face button.
    West,
    /// Button 3: north face button.
    North,
    /// Button 4: left bumper.
    LeftBumper,
    /// Button 5: right bumper.
    RightBumper,
    /// Button 6: left trigger.
    LeftTrigger,
    /// Button 7: right trigger.
    RightTrigger,
    /// Button 8: select, view or share.
    Select,
    /// Button 9: start, menu or options.
    Start,
    /// Button 10: left stick press.
    LeftStick,
    /// Button 11: right stick press.
    RightStick,
    /// Button 12: d-pad up.
    DPadUp,
    /// Button 13: d-pad down.
    DPadDown,
    /// Button 14: d-pad left.
    DPadLeft,
    /// Button 15: d-pad right.
    DPadRight,
}

/// The standardized gamepad axis behind a host axis index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostGamepadAxis {
    /// Axis 0: left stick X.
    LeftX,
    /// Axis 1: left stick Y.
    LeftY,
    /// Axis 2: right stick X.
    RightX,
    /// Axis 3: right stick Y.
    RightY,
    /// Axis 4: left trigger pressure on backends that expose it.
    LeftTrigger,
    /// Axis 5: right trigger pressure on backends that expose it.
    RightTrigger,
}

/// The family of a connected gamepad, used for display labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GamepadKind {
    /// An Xbox-style pad.
    #[default]
    Xbox,
    /// A PlayStation-style pad.
    PlayStation,
    /// A Switch-style pad.
    Switch,
    /// An unrecognized pad that still reports the standard layout.
    Generic,
}

/// The sensor behind a device-motion sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceMotionKind {
    /// Linear acceleration.
    Accelerometer,
    /// Rotation rate.
    Gyro,
}

/// One platform-neutral event produced by the window backend.
///
/// Timestamps are not carried per event: [`UserInputService::
/// dispatch_batch`](crate::UserInputService::dispatch_batch) takes the batch
/// timestamp, which gesture thresholds use. The backend must preserve the
/// operating-system order of the events it places in a batch.
#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    /// A physical key went down or up.
    Key {
        /// The physical key position.
        physical: HostKey,
        /// Down or up.
        state: HostButtonState,
        /// True only for an operating-system auto-repeat.
        repeat: bool,
    },
    /// Composed or IME text. Delivered only to a focused `TextBox`.
    Text {
        /// The composed text.
        text: String,
    },
    /// Cursor motion in client pixels, top-left origin, Y down.
    CursorMove {
        /// Absolute X in full-window pixels.
        x: f32,
        /// Absolute Y in full-window pixels.
        y: f32,
        /// Raw relative X motion.
        dx: f32,
        /// Raw relative Y motion.
        dy: f32,
    },
    /// A mouse button went down or up.
    MouseButton {
        /// The button.
        button: HostMouseButton,
        /// Down or up.
        state: HostButtonState,
    },
    /// Wheel motion in notches; positive is forward, away from the user.
    Wheel {
        /// Signed wheel detents, possibly fractional.
        notches: f32,
    },
    /// A touch contact changed phase.
    Touch {
        /// A stable contact identifier for the lifetime of the contact.
        id: u64,
        /// The phase.
        phase: HostTouchPhase,
        /// X in full-window client pixels.
        x: f32,
        /// Y in full-window client pixels.
        y: f32,
    },
    /// A gamepad became available in a host-assigned slot.
    GamepadConnected {
        /// One-based slot in `1..=8`.
        slot: u8,
        /// The pad family.
        kind: GamepadKind,
    },
    /// A gamepad was removed from its slot.
    GamepadDisconnected {
        /// One-based slot in `1..=8`.
        slot: u8,
    },
    /// A gamepad button or trigger changed value.
    GamepadButton {
        /// One-based slot in `1..=8`.
        slot: u8,
        /// The normalized control.
        button: HostGamepadButton,
        /// Digital buttons report `0` or `1`; triggers report `0..=1`.
        value: f32,
    },
    /// A gamepad axis changed value.
    GamepadAxis {
        /// One-based slot in `1..=8`.
        slot: u8,
        /// The normalized axis.
        axis: HostGamepadAxis,
        /// Raw axis value; sticks are in `-1..=1`.
        value: f32,
    },
    /// The main client window gained or lost keyboard focus.
    WindowFocus {
        /// True when focus was gained.
        focused: bool,
    },
    /// An optional device-motion sample.
    DeviceMotion {
        /// The sensor.
        kind: DeviceMotionKind,
        /// The sample value.
        value: Vector3,
    },
}

use rbx_math::Vector3;

use crate::KeyCode;

impl KeyCode {
    /// Maps a physical host key to its script-visible code.
    ///
    /// Returns `None` for keys the input stream drops: `F16`..`F24`, media,
    /// browser and launch keys, and any physical position without a `KeyCode`
    /// item.
    pub fn from_host_key(physical: HostKey) -> Option<Self> {
        use crate::KeyCode as K;
        use HostKey as H;
        Some(match physical {
            H::KeyA => K::A,
            H::KeyB => K::B,
            H::KeyC => K::C,
            H::KeyD => K::D,
            H::KeyE => K::E,
            H::KeyF => K::F,
            H::KeyG => K::G,
            H::KeyH => K::H,
            H::KeyI => K::I,
            H::KeyJ => K::J,
            H::KeyK => K::K,
            H::KeyL => K::L,
            H::KeyM => K::M,
            H::KeyN => K::N,
            H::KeyO => K::O,
            H::KeyP => K::P,
            H::KeyQ => K::Q,
            H::KeyR => K::R,
            H::KeyS => K::S,
            H::KeyT => K::T,
            H::KeyU => K::U,
            H::KeyV => K::V,
            H::KeyW => K::W,
            H::KeyX => K::X,
            H::KeyY => K::Y,
            H::KeyZ => K::Z,
            H::Digit0 => K::Zero,
            H::Digit1 => K::One,
            H::Digit2 => K::Two,
            H::Digit3 => K::Three,
            H::Digit4 => K::Four,
            H::Digit5 => K::Five,
            H::Digit6 => K::Six,
            H::Digit7 => K::Seven,
            H::Digit8 => K::Eight,
            H::Digit9 => K::Nine,
            H::Backquote => K::Backquote,
            H::Minus => K::Minus,
            H::Equal => K::Equals,
            H::BracketLeft => K::LeftBracket,
            H::BracketRight => K::RightBracket,
            H::Backslash => K::BackSlash,
            H::Semicolon => K::Semicolon,
            H::Quote => K::Quote,
            H::Comma => K::Comma,
            H::Period => K::Period,
            H::Slash => K::Slash,
            H::IntlBackslash => K::BackSlash,
            H::IntlRo => K::Slash,
            H::IntlYen => K::BackSlash,
            H::Enter => K::Return,
            H::NumpadEnter => K::KeypadEnter,
            H::Escape => K::Escape,
            H::Backspace => K::Backspace,
            H::Tab => K::Tab,
            H::Space => K::Space,
            H::CapsLock => K::CapsLock,
            H::NumLock => K::NumLock,
            H::ScrollLock => K::ScrollLock,
            H::Pause => K::Pause,
            H::Break => K::Break,
            H::PrintScreen => K::Print,
            H::SysReq => K::SysReq,
            H::ContextMenu => K::Menu,
            H::Power => K::Power,
            H::Clear => K::Clear,
            H::Help => K::Help,
            H::Insert => K::Insert,
            H::Delete => K::Delete,
            H::Home => K::Home,
            H::End => K::End,
            H::PageUp => K::PageUp,
            H::PageDown => K::PageDown,
            H::ArrowUp => K::Up,
            H::ArrowDown => K::Down,
            H::ArrowLeft => K::Left,
            H::ArrowRight => K::Right,
            H::ShiftLeft => K::LeftShift,
            H::ShiftRight => K::RightShift,
            H::ControlLeft => K::LeftControl,
            H::ControlRight => K::RightControl,
            H::AltLeft => K::LeftAlt,
            H::AltRight => K::RightAlt,
            H::MetaLeft => K::LeftMeta,
            H::MetaRight => K::RightMeta,
            H::SuperLeft => K::LeftSuper,
            H::SuperRight => K::RightSuper,
            H::F1 => K::F1,
            H::F2 => K::F2,
            H::F3 => K::F3,
            H::F4 => K::F4,
            H::F5 => K::F5,
            H::F6 => K::F6,
            H::F7 => K::F7,
            H::F8 => K::F8,
            H::F9 => K::F9,
            H::F10 => K::F10,
            H::F11 => K::F11,
            H::F12 => K::F12,
            H::F13 => K::F13,
            H::F14 => K::F14,
            H::F15 => K::F15,
            H::F16 | H::F17 | H::F18 | H::F19 | H::F20 | H::F21 | H::F22 | H::F23 | H::F24 => {
                return None;
            }
            H::Numpad0 => K::KeypadZero,
            H::Numpad1 => K::KeypadOne,
            H::Numpad2 => K::KeypadTwo,
            H::Numpad3 => K::KeypadThree,
            H::Numpad4 => K::KeypadFour,
            H::Numpad5 => K::KeypadFive,
            H::Numpad6 => K::KeypadSix,
            H::Numpad7 => K::KeypadSeven,
            H::Numpad8 => K::KeypadEight,
            H::Numpad9 => K::KeypadNine,
            H::NumpadDecimal => K::KeypadPeriod,
            H::NumpadDivide => K::KeypadDivide,
            H::NumpadMultiply => K::KeypadMultiply,
            H::NumpadSubtract => K::KeypadMinus,
            H::NumpadAdd => K::KeypadPlus,
            H::NumpadEqual => K::KeypadEquals,
            H::Lang1 => K::World0,
            H::Lang2 => K::World1,
            H::Lang3 => K::World2,
            H::Lang4 => K::World3,
            H::Lang5 => K::World4,
            H::Intl1 => K::World5,
            H::Intl2 => K::World6,
            H::Intl3 => K::World7,
            H::Intl4 => K::World8,
            H::Intl5 => K::World9,
            H::Intl6 => K::World10,
            H::Intl7 => K::World11,
            H::Intl8 => K::World12,
            H::Intl9 => K::World13,
            H::World(index) if index <= 95 => KeyCode::from_value(160 + u32::from(index))?,
            H::World(_) => return None,
            H::MediaPlayPause
            | H::MediaTrackNext
            | H::MediaTrackPrevious
            | H::MediaStop
            | H::BrowserBack
            | H::BrowserForward
            | H::BrowserRefresh
            | H::BrowserHome
            | H::LaunchMail
            | H::LaunchMediaPlayer
            | H::LaunchApp1
            | H::LaunchApp2 => return None,
        })
    }
}

impl HostGamepadButton {
    /// The normalized `KeyCode` of this button.
    pub const fn key_code(self) -> KeyCode {
        match self {
            Self::South => KeyCode::ButtonA,
            Self::East => KeyCode::ButtonB,
            Self::West => KeyCode::ButtonX,
            Self::North => KeyCode::ButtonY,
            Self::LeftBumper => KeyCode::ButtonL1,
            Self::RightBumper => KeyCode::ButtonR1,
            Self::LeftTrigger => KeyCode::ButtonL2,
            Self::RightTrigger => KeyCode::ButtonR2,
            Self::Select => KeyCode::ButtonSelect,
            Self::Start => KeyCode::ButtonStart,
            Self::LeftStick => KeyCode::ButtonL3,
            Self::RightStick => KeyCode::ButtonR3,
            Self::DPadUp => KeyCode::DPadUp,
            Self::DPadDown => KeyCode::DPadDown,
            Self::DPadLeft => KeyCode::DPadLeft,
            Self::DPadRight => KeyCode::DPadRight,
        }
    }

    /// Whether this control is an analog trigger.
    pub const fn is_trigger(self) -> bool {
        matches!(self, Self::LeftTrigger | Self::RightTrigger)
    }
}

impl HostMouseButton {
    /// The script-visible [`UserInputType`](crate::UserInputType) of the button.
    pub const fn user_input_type(self) -> crate::UserInputType {
        match self {
            Self::Left => crate::UserInputType::MouseButton1,
            Self::Right => crate::UserInputType::MouseButton2,
            Self::Middle => crate::UserInputType::MouseButton3,
        }
    }
}
