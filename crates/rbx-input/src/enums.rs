//! Script-visible enumerations of the input contract.
//!
//! The numeric values are the pinned values of the engine API dump. They are
//! part of the contract because scripts can compare, serialize and pass the
//! numbers across the Luau boundary.

/// The source class of an [`InputObject`](crate::InputObject).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(u32)]
pub enum UserInputType {
    /// The primary mouse button.
    MouseButton1 = 0,
    /// The secondary mouse button.
    MouseButton2 = 1,
    /// The middle mouse button.
    MouseButton3 = 2,
    /// One wheel detent.
    MouseWheel = 3,
    /// Relative or absolute mouse motion.
    MouseMovement = 4,
    /// A touch contact.
    Touch = 7,
    /// A keyboard key.
    Keyboard = 8,
    /// Legacy focus input type; never produced by this pipeline.
    Focus = 9,
    /// An accelerometer sample.
    Accelerometer = 10,
    /// A gyroscope sample.
    Gyro = 11,
    /// Gamepad slot one.
    Gamepad1 = 12,
    /// Gamepad slot two.
    Gamepad2 = 13,
    /// Gamepad slot three.
    Gamepad3 = 14,
    /// Gamepad slot four.
    Gamepad4 = 15,
    /// Gamepad slot five.
    Gamepad5 = 16,
    /// Gamepad slot six.
    Gamepad6 = 17,
    /// Gamepad slot seven.
    Gamepad7 = 18,
    /// Gamepad slot eight.
    Gamepad8 = 19,
    /// Legacy text-input type; never produced by this pipeline.
    TextInput = 20,
    /// Legacy input-method type; never produced by this pipeline.
    InputMethod = 21,
    /// No input, or an unmatched input type.
    #[default]
    None = 22,
}

impl UserInputType {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::MouseButton1 => "MouseButton1",
            Self::MouseButton2 => "MouseButton2",
            Self::MouseButton3 => "MouseButton3",
            Self::MouseWheel => "MouseWheel",
            Self::MouseMovement => "MouseMovement",
            Self::Touch => "Touch",
            Self::Keyboard => "Keyboard",
            Self::Focus => "Focus",
            Self::Accelerometer => "Accelerometer",
            Self::Gyro => "Gyro",
            Self::Gamepad1 => "Gamepad1",
            Self::Gamepad2 => "Gamepad2",
            Self::Gamepad3 => "Gamepad3",
            Self::Gamepad4 => "Gamepad4",
            Self::Gamepad5 => "Gamepad5",
            Self::Gamepad6 => "Gamepad6",
            Self::Gamepad7 => "Gamepad7",
            Self::Gamepad8 => "Gamepad8",
            Self::TextInput => "TextInput",
            Self::InputMethod => "InputMethod",
            Self::None => "None",
        }
    }

    /// The numeric enum value.
    pub const fn value(self) -> u32 {
        self as u32
    }

    /// The one-based gamepad slot, or `None` for a non-gamepad type.
    pub const fn gamepad_slot(self) -> Option<u8> {
        match self {
            Self::Gamepad1 => Some(1),
            Self::Gamepad2 => Some(2),
            Self::Gamepad3 => Some(3),
            Self::Gamepad4 => Some(4),
            Self::Gamepad5 => Some(5),
            Self::Gamepad6 => Some(6),
            Self::Gamepad7 => Some(7),
            Self::Gamepad8 => Some(8),
            _ => None,
        }
    }

    /// The gamepad type for a one-based slot in `1..=8`.
    pub const fn from_gamepad_slot(slot: u8) -> Option<Self> {
        match slot {
            1 => Some(Self::Gamepad1),
            2 => Some(Self::Gamepad2),
            3 => Some(Self::Gamepad3),
            4 => Some(Self::Gamepad4),
            5 => Some(Self::Gamepad5),
            6 => Some(Self::Gamepad6),
            7 => Some(Self::Gamepad7),
            8 => Some(Self::Gamepad8),
            _ => None,
        }
    }

    /// Whether this type is a gamepad slot.
    pub const fn is_gamepad(self) -> bool {
        matches!(
            self,
            Self::Gamepad1
                | Self::Gamepad2
                | Self::Gamepad3
                | Self::Gamepad4
                | Self::Gamepad5
                | Self::Gamepad6
                | Self::Gamepad7
                | Self::Gamepad8
        )
    }
}

/// The phase of a logical input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(u32)]
pub enum UserInputState {
    /// The input became active.
    Begin = 0,
    /// The input changed while active.
    Change = 1,
    /// The input ended normally.
    End = 2,
    /// The input was cancelled by the engine.
    Cancel = 3,
    /// No live state; the initial value of a fresh [`InputObject`](crate::InputObject).
    #[default]
    None = 4,
}

impl UserInputState {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Begin => "Begin",
            Self::Change => "Change",
            Self::End => "End",
            Self::Cancel => "Cancel",
            Self::None => "None",
        }
    }

    /// The numeric enum value.
    pub const fn value(self) -> u32 {
        self as u32
    }
}

/// How the mouse cursor behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum MouseBehavior {
    /// The cursor follows the operating-system pointer.
    #[default]
    Default = 0,
    /// The logical cursor is pinned to the centre of the client area.
    LockCenter = 1,
    /// The logical cursor is pinned where it was when the lock took effect.
    LockCurrentPosition = 2,
}

impl MouseBehavior {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::LockCenter => "LockCenter",
            Self::LockCurrentPosition => "LockCurrentPosition",
        }
    }
}

/// A keyboard modifier class used by `InputObject:IsModifierKeyDown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ModifierKey {
    /// Either Shift key.
    Shift = 0,
    /// Either Control key.
    Ctrl = 1,
    /// Either Alt key.
    Alt = 2,
    /// Either Meta key.
    Meta = 3,
}

impl ModifierKey {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shift => "Shift",
            Self::Ctrl => "Ctrl",
            Self::Alt => "Alt",
            Self::Meta => "Meta",
        }
    }
}

/// The most recently used input class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum PreferredInput {
    /// Keyboard and mouse.
    #[default]
    KeyboardAndMouse = 0,
    /// A standard gamepad.
    Gamepad = 1,
    /// A touch screen.
    Touch = 2,
    /// A VR micro-gamepad; never produced by this pipeline.
    MicroGamepad = 3,
}

impl PreferredInput {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::KeyboardAndMouse => "KeyboardAndMouse",
            Self::Gamepad => "Gamepad",
            Self::Touch => "Touch",
            Self::MicroGamepad => "MicroGamepad",
        }
    }
}

/// How much pointer input a GUI object claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(u32)]
pub enum InputSink {
    /// Claim nothing.
    #[default]
    None = 0,
    /// Claim primary activation of the object.
    Activate = 1,
    /// Claim every pointer input over the object.
    All = 100,
}

impl InputSink {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Activate => "Activate",
            Self::All => "All",
        }
    }
}

/// Named `ContextActionService` priority levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ContextActionPriority {
    /// Priority 1000.
    Low = 1000,
    /// Priority 2000, the default of `BindAction`.
    Medium = 2000,
    /// Priority 3000.
    High = 3000,
}

impl ContextActionPriority {
    /// The numeric priority.
    pub const fn value(self) -> i32 {
        self as i32
    }
}

/// The return value of a `ContextActionService` handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ContextActionResult {
    /// Claim the input and stop the traversal.
    Sink = 0,
    /// Continue to the next matching action.
    Pass = 1,
}

impl ContextActionResult {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sink => "Sink",
            Self::Pass => "Pass",
        }
    }
}

/// The dominant axis of a touch gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum SwipeDirection {
    /// Positive X.
    Right = 0,
    /// Negative X.
    Left = 1,
    /// Negative Y (up on screen).
    Up = 2,
    /// Positive Y (down on screen).
    Down = 3,
    /// No dominant axis.
    #[default]
    None = 4,
}

impl SwipeDirection {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Right => "Right",
            Self::Left => "Left",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::None => "None",
        }
    }

    /// The dominant axis of a displacement, with horizontal winning ties.
    pub fn from_delta(delta: Vector2) -> Self {
        if delta.x == 0.0 && delta.y == 0.0 {
            return Self::None;
        }
        if delta.x.abs() >= delta.y.abs() {
            if delta.x > 0.0 {
                Self::Right
            } else {
                Self::Left
            }
        } else if delta.y > 0.0 {
            Self::Down
        } else {
            Self::Up
        }
    }
}

use rbx_math::Vector2;

/// A property of an [`InputObject`](crate::InputObject), as reported by its
/// `Changed` and `GetPropertyChangedSignal` signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputObjectProperty {
    /// `UserInputType`.
    UserInputType,
    /// `KeyCode`.
    KeyCode,
    /// `UserInputState`.
    UserInputState,
    /// `Position`.
    Position,
    /// `Delta`.
    Delta,
}

impl InputObjectProperty {
    /// The property name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::UserInputType => "UserInputType",
            Self::KeyCode => "KeyCode",
            Self::UserInputState => "UserInputState",
            Self::Position => "Position",
            Self::Delta => "Delta",
        }
    }
}

macro_rules! keycodes {
    ($( $name:ident = $value:literal, )*) => {
        /// A physical key, gamepad control or pseudo input code.
        ///
        /// The numeric values are the pinned engine enum values. Items that
        /// describe a shifted character (`Plus`, `At`, `QuotedDouble`, ...) are
        /// valid for bindings and display but are never produced by the
        /// physical-position mapping.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u32)]
        pub enum KeyCode {
            $(
                #[doc = concat!("The `", stringify!($name), "` key code.")]
                $name = $value,
            )*
        }

        impl KeyCode {
            /// The item name as script sees it.
            pub const fn name(self) -> &'static str {
                match self {
                    $( Self::$name => stringify!($name), )*
                }
            }

            /// Resolves a numeric enum value.
            pub const fn from_value(value: u32) -> Option<Self> {
                match value {
                    $( $value => Some(Self::$name), )*
                    _ => None,
                }
            }
        }
    };
}

keycodes! {
    None = 0,
    Backspace = 8,
    Tab = 9,
    Clear = 12,
    Return = 13,
    Pause = 19,
    Escape = 27,
    Space = 32,
    QuotedDouble = 34,
    Hash = 35,
    Dollar = 36,
    Percent = 37,
    Ampersand = 38,
    Quote = 39,
    LeftParenthesis = 40,
    RightParenthesis = 41,
    Asterisk = 42,
    Plus = 43,
    Comma = 44,
    Minus = 45,
    Period = 46,
    Slash = 47,
    Zero = 48,
    One = 49,
    Two = 50,
    Three = 51,
    Four = 52,
    Five = 53,
    Six = 54,
    Seven = 55,
    Eight = 56,
    Nine = 57,
    Colon = 58,
    Semicolon = 59,
    LessThan = 60,
    Equals = 61,
    GreaterThan = 62,
    Question = 63,
    At = 64,
    LeftBracket = 91,
    BackSlash = 92,
    RightBracket = 93,
    Caret = 94,
    Underscore = 95,
    Backquote = 96,
    A = 97,
    B = 98,
    C = 99,
    D = 100,
    E = 101,
    F = 102,
    G = 103,
    H = 104,
    I = 105,
    J = 106,
    K = 107,
    L = 108,
    M = 109,
    N = 110,
    O = 111,
    P = 112,
    Q = 113,
    R = 114,
    S = 115,
    T = 116,
    U = 117,
    V = 118,
    W = 119,
    X = 120,
    Y = 121,
    Z = 122,
    LeftCurly = 123,
    Pipe = 124,
    RightCurly = 125,
    Tilde = 126,
    Delete = 127,
    World0 = 160,
    World1 = 161,
    World2 = 162,
    World3 = 163,
    World4 = 164,
    World5 = 165,
    World6 = 166,
    World7 = 167,
    World8 = 168,
    World9 = 169,
    World10 = 170,
    World11 = 171,
    World12 = 172,
    World13 = 173,
    World14 = 174,
    World15 = 175,
    World16 = 176,
    World17 = 177,
    World18 = 178,
    World19 = 179,
    World20 = 180,
    World21 = 181,
    World22 = 182,
    World23 = 183,
    World24 = 184,
    World25 = 185,
    World26 = 186,
    World27 = 187,
    World28 = 188,
    World29 = 189,
    World30 = 190,
    World31 = 191,
    World32 = 192,
    World33 = 193,
    World34 = 194,
    World35 = 195,
    World36 = 196,
    World37 = 197,
    World38 = 198,
    World39 = 199,
    World40 = 200,
    World41 = 201,
    World42 = 202,
    World43 = 203,
    World44 = 204,
    World45 = 205,
    World46 = 206,
    World47 = 207,
    World48 = 208,
    World49 = 209,
    World50 = 210,
    World51 = 211,
    World52 = 212,
    World53 = 213,
    World54 = 214,
    World55 = 215,
    World56 = 216,
    World57 = 217,
    World58 = 218,
    World59 = 219,
    World60 = 220,
    World61 = 221,
    World62 = 222,
    World63 = 223,
    World64 = 224,
    World65 = 225,
    World66 = 226,
    World67 = 227,
    World68 = 228,
    World69 = 229,
    World70 = 230,
    World71 = 231,
    World72 = 232,
    World73 = 233,
    World74 = 234,
    World75 = 235,
    World76 = 236,
    World77 = 237,
    World78 = 238,
    World79 = 239,
    World80 = 240,
    World81 = 241,
    World82 = 242,
    World83 = 243,
    World84 = 244,
    World85 = 245,
    World86 = 246,
    World87 = 247,
    World88 = 248,
    World89 = 249,
    World90 = 250,
    World91 = 251,
    World92 = 252,
    World93 = 253,
    World94 = 254,
    World95 = 255,
    KeypadZero = 256,
    KeypadOne = 257,
    KeypadTwo = 258,
    KeypadThree = 259,
    KeypadFour = 260,
    KeypadFive = 261,
    KeypadSix = 262,
    KeypadSeven = 263,
    KeypadEight = 264,
    KeypadNine = 265,
    KeypadPeriod = 266,
    KeypadDivide = 267,
    KeypadMultiply = 268,
    KeypadMinus = 269,
    KeypadPlus = 270,
    KeypadEnter = 271,
    KeypadEquals = 272,
    Up = 273,
    Down = 274,
    Right = 275,
    Left = 276,
    Insert = 277,
    Home = 278,
    End = 279,
    PageUp = 280,
    PageDown = 281,
    F1 = 282,
    F2 = 283,
    F3 = 284,
    F4 = 285,
    F5 = 286,
    F6 = 287,
    F7 = 288,
    F8 = 289,
    F9 = 290,
    F10 = 291,
    F11 = 292,
    F12 = 293,
    F13 = 294,
    F14 = 295,
    F15 = 296,
    NumLock = 300,
    CapsLock = 301,
    ScrollLock = 302,
    RightShift = 303,
    LeftShift = 304,
    RightControl = 305,
    LeftControl = 306,
    RightAlt = 307,
    LeftAlt = 308,
    RightMeta = 309,
    LeftMeta = 310,
    LeftSuper = 311,
    RightSuper = 312,
    Mode = 313,
    Compose = 314,
    Help = 315,
    Print = 316,
    SysReq = 317,
    Break = 318,
    Menu = 319,
    Power = 320,
    Euro = 321,
    Undo = 322,
    ButtonX = 1000,
    ButtonY = 1001,
    ButtonA = 1002,
    ButtonB = 1003,
    ButtonR1 = 1004,
    ButtonL1 = 1005,
    ButtonR2 = 1006,
    ButtonL2 = 1007,
    ButtonR3 = 1008,
    ButtonL3 = 1009,
    ButtonStart = 1010,
    ButtonSelect = 1011,
    DPadLeft = 1012,
    DPadRight = 1013,
    DPadUp = 1014,
    DPadDown = 1015,
    Thumbstick1 = 1016,
    Thumbstick2 = 1017,
    Thumbstick1Up = 1018,
    Thumbstick1Down = 1019,
    Thumbstick1Left = 1020,
    Thumbstick1Right = 1021,
    Thumbstick2Up = 1022,
    Thumbstick2Down = 1023,
    Thumbstick2Left = 1024,
    Thumbstick2Right = 1025,
    MouseLeftButton = 1026,
    MouseRightButton = 1027,
    MouseMiddleButton = 1028,
    MouseBackButton = 1029,
    MouseNoButton = 1030,
    MouseX = 1031,
    MouseY = 1032,
    MousePosition = 1033,
    TouchPosition = 1034,
    MouseWheel = 1035,
    TrackpadPan = 1040,
    TrackpadPinch = 1045,
    MouseDelta = 1048,
    TouchDelta = 1049,
    TouchPinch = 1050,
    ButtonCenter = 1051,
    ButtonBack = 1052,
    ButtonUp = 1053,
    ButtonDown = 1054,
    ButtonLeft = 1055,
    ButtonRight = 1056,
    RotationRate = 1061,
    PitchRate = 1062,
    YawRate = 1063,
    RollRate = 1064,
    LinearAcceleration = 1070,
    Gravity = 1075,
    PitchTilt = 1080,
    RollTilt = 1081,
    SpatialOrientation = 1082,
}

impl KeyCode {
    /// Whether this code is a keyboard key.
    pub const fn is_keyboard(self) -> bool {
        (self as u32) < 1000
    }

    /// Whether this code is a normalized gamepad control.
    ///
    /// Covers the face/shoulder buttons, the D-pad, the thumbsticks and their
    /// directions, and the extended button set (`ButtonCenter` and the
    /// directional `ButtonBack`/`ButtonUp`/... codes).
    pub const fn is_gamepad(self) -> bool {
        let value = self as u32;
        (value >= 1000 && value <= 1025) || (value >= 1051 && value <= 1056)
    }

    /// Whether this code is a mouse pseudo control.
    pub const fn is_mouse(self) -> bool {
        let value = self as u32;
        matches!(value, 1026..=1035 | 1040 | 1045 | 1048 | 1049 | 1050)
    }
}
