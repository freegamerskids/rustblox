//! Window policy for the windowed player client.
//!
//! The runner module owns the winit window and event loop; this module owns
//! the decisions those calls make, so every rule is unit-testable without a
//! display:
//!
//! - logical versus physical pixels under fractional DPI scaling;
//! - the windowed/borderless-fullscreen mode and its keyboard shortcut;
//! - the cursor image, visibility and lock presented for the current
//!   `UserInputService` state;
//! - the IME allowance and composition state of a focused `TextBox`;
//! - the rustblox window icon, drawn at runtime rather than shipped as an
//!   asset.
//!
//! The observable contract is in `docs/spec/player-play.md` sections 3.4-3.6.
//! Every value here is a plain decision; the runner performs the winit calls.

use rbx_math::Vector2;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::keyboard::KeyCode;
use winit::window::CursorIcon;

/// The window title. rustblox branding, never Roblox's.
pub const WINDOW_TITLE: &str = "rustblox";

/// The minimum logical client width, in pixels.
pub const MIN_LOGICAL_WIDTH: u32 = 320;
/// The minimum logical client height, in pixels.
pub const MIN_LOGICAL_HEIGHT: u32 = 200;

/// The minimum inner size a user can drag the window to.
pub const fn min_inner_size() -> LogicalSize<u32> {
    LogicalSize::new(MIN_LOGICAL_WIDTH, MIN_LOGICAL_HEIGHT)
}

/// The window presentation mode the client keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowMode {
    /// Decorated, resizable window.
    #[default]
    Windowed,
    /// Borderless fullscreen on the monitor the window is on.
    Fullscreen,
}

impl WindowMode {
    /// The mode a fullscreen toggle produces.
    pub fn toggled(self) -> Self {
        match self {
            Self::Windowed => Self::Fullscreen,
            Self::Fullscreen => Self::Windowed,
        }
    }

    /// Whether the mode covers the monitor.
    pub fn is_fullscreen(self) -> bool {
        self == Self::Fullscreen
    }

    /// The winit fullscreen request for the mode.
    ///
    /// Fullscreen is always borderless: the client never changes the monitor's
    /// video mode, so the desktop and other windows keep their layout.
    pub fn fullscreen(self) -> Option<winit::window::Fullscreen> {
        match self {
            Self::Windowed => None,
            Self::Fullscreen => Some(winit::window::Fullscreen::Borderless(None)),
        }
    }
}

/// A command the window itself consumes before input reaches the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    /// Toggle borderless fullscreen.
    ToggleFullscreen,
    /// Copy the focused `TextBox` selection to the system clipboard.
    CopyText,
    /// Paste the system clipboard into the focused `TextBox`.
    PasteText,
}

/// The modifier state at the time a key event arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    /// Control is held.
    pub control: bool,
    /// Alt is held.
    pub alt: bool,
    /// Shift is held.
    pub shift: bool,
    /// Meta (Super/Command/Windows) is held.
    pub meta: bool,
}

impl Modifiers {
    /// Reads winit's modifier state.
    pub fn from_winit(state: winit::keyboard::ModifiersState) -> Self {
        Self {
            control: state.control_key(),
            alt: state.alt_key(),
            shift: state.shift_key(),
            meta: state.super_key(),
        }
    }
}

/// The window command a physical key press selects, if any.
///
/// `F11` and `Alt+Enter` toggle fullscreen. `Ctrl`/`Meta` plus `C` and `V` are
/// the clipboard shortcuts; the caller applies those only while a player
/// `TextBox` holds keyboard focus.
pub fn window_command(key: KeyCode, modifiers: Modifiers) -> Option<WindowCommand> {
    match key {
        KeyCode::F11 => Some(WindowCommand::ToggleFullscreen),
        KeyCode::Enter if modifiers.alt => Some(WindowCommand::ToggleFullscreen),
        KeyCode::KeyC if (modifiers.control || modifiers.meta) && !modifiers.alt => {
            Some(WindowCommand::CopyText)
        }
        KeyCode::KeyV if (modifiers.control || modifiers.meta) && !modifiers.alt => {
            Some(WindowCommand::PasteText)
        }
        _ => None,
    }
}

/// Clamps a window scale factor into a usable positive, finite value.
pub fn sanitize_scale_factor(scale_factor: f64) -> f64 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    }
}

/// Converts a physical client size into the logical viewport scripts see.
///
/// The result keeps fractional logical pixels (a 1601-pixel-wide window at
/// 1.25 scale is 1280.8 logical pixels) and never drops below one pixel per
/// axis.
pub fn logical_viewport(size: PhysicalSize<u32>, scale_factor: f64) -> Vector2 {
    let scale = sanitize_scale_factor(scale_factor);
    let axis = |physical: u32| ((physical as f64) / scale) as f32;
    Vector2::new(axis(size.width).max(1.0), axis(size.height).max(1.0))
}

/// Converts a logical client position into the physical position winit wants.
pub fn physical_position(position: Vector2, scale_factor: f64) -> PhysicalPosition<f64> {
    let scale = sanitize_scale_factor(scale_factor);
    PhysicalPosition::new(f64::from(position.x) * scale, f64::from(position.y) * scale)
}

/// Converts a logical client position into physical pixels inside a window.
///
/// The point is clamped to the last addressable pixel so the OS never receives
/// a warp or IME anchor outside the surface.
pub fn clamped_physical_position(
    position: Vector2,
    scale_factor: f64,
    size: PhysicalSize<u32>,
) -> PhysicalPosition<f64> {
    let position = physical_position(position, scale_factor);
    let max_x = f64::from(size.width.saturating_sub(1));
    let max_y = f64::from(size.height.saturating_sub(1));
    PhysicalPosition::new(position.x.clamp(0.0, max_x), position.y.clamp(0.0, max_y))
}

/// The physical centre of the client area.
pub fn physical_centre(size: PhysicalSize<u32>) -> PhysicalPosition<f64> {
    PhysicalPosition::new(f64::from(size.width) / 2.0, f64::from(size.height) / 2.0)
}

/// The winit IME cursor anchor for a logical client rectangle.
///
/// The anchor is the bottom-left corner of the box, so the platform candidate
/// window appears beside the caret line rather than over the text.
pub fn ime_cursor_anchor(
    position: Vector2,
    size: Vector2,
    scale_factor: f64,
    window: PhysicalSize<u32>,
) -> (PhysicalPosition<f64>, PhysicalSize<u32>) {
    let scale = sanitize_scale_factor(scale_factor);
    let logical_height = if size.y.is_finite() && size.y > 0.0 {
        size.y
    } else {
        1.0
    };
    let anchor = Vector2::new(position.x, position.y + logical_height);
    let anchor = clamped_physical_position(anchor, scale, window);
    let width = (f64::from(size.x.max(1.0)) * scale).round().max(1.0) as u32;
    let height = (f64::from(logical_height) * scale).round().max(1.0) as u32;
    (anchor, PhysicalSize::new(width, height))
}

/// Which `MouseBehavior` position a lock uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LockTarget {
    /// `MouseBehavior.LockCenter`.
    Center,
    /// `MouseBehavior.LockCurrentPosition`, using the position the engine
    /// reports for the locked pointer.
    Current(Vector2),
}

/// The winit work one lock transition needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LockPlan {
    /// The grab to install, or `None` to release.
    pub grab: Option<winit::window::CursorGrabMode>,
    /// The physical position to warp the OS pointer to, when the platform
    /// supports warping.
    pub warp: Option<PhysicalPosition<f64>>,
}

/// The grab modes tried in order for a locked pointer.
///
/// `Confined` keeps absolute `CursorMoved` positions inside the window, which
/// is the only relative-motion source every winit backend provides. `Locked`
/// is the fallback where confinement is unsupported.
pub const LOCK_GRAB_ORDER: [winit::window::CursorGrabMode; 2] = [
    winit::window::CursorGrabMode::Confined,
    winit::window::CursorGrabMode::Locked,
];

/// Plans the winit calls for entering or leaving a mouse lock.
///
/// `reported` is the engine's reported full-window pointer position; it is
/// used for `LockCurrentPosition` and for restoring the pointer on release.
pub fn lock_plan(
    locked: bool,
    target: LockTarget,
    reported: Vector2,
    scale_factor: f64,
    window: PhysicalSize<u32>,
) -> LockPlan {
    if locked {
        let anchor = match target {
            LockTarget::Center => physical_centre(window),
            LockTarget::Current(position) => {
                clamped_physical_position(position, scale_factor, window)
            }
        };
        LockPlan {
            grab: Some(LOCK_GRAB_ORDER[0]),
            warp: Some(anchor),
        }
    } else {
        LockPlan {
            grab: None,
            warp: Some(clamped_physical_position(reported, scale_factor, window)),
        }
    }
}

/// The reported physical anchor a locked pointer keeps while confined.
pub fn lock_anchor(
    target: LockTarget,
    scale_factor: f64,
    window: PhysicalSize<u32>,
) -> PhysicalPosition<f64> {
    match target {
        LockTarget::Center => physical_centre(window),
        LockTarget::Current(position) => clamped_physical_position(position, scale_factor, window),
    }
}

/// The `OverrideMouseIconBehavior` item value a core script set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseIconOverride {
    /// No override; `MouseIconEnabled` decides.
    #[default]
    None,
    /// Show the cursor even while locked or when `MouseIconEnabled` is false.
    ForceShow,
    /// Hide the cursor even when `MouseIconEnabled` is true.
    ForceHide,
}

impl MouseIconOverride {
    /// Reads the reflected enum value.
    pub fn from_value(value: u32) -> Self {
        match value {
            1 => Self::ForceShow,
            2 => Self::ForceHide,
            _ => Self::None,
        }
    }
}

/// The cursor the window presents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorChoice {
    /// No cursor at all.
    Hidden,
    /// A platform cursor shape.
    System(CursorIcon),
    /// A content image, such as a package cursor texture.
    ///
    /// The runner decodes the image and shows `fallback` until it is ready or
    /// when the platform cannot use a custom cursor.
    Custom {
        /// The content reference to resolve.
        asset: String,
        /// The platform cursor used until the image resolves.
        fallback: CursorIcon,
    },
}

/// The client state the cursor choice depends on.
#[derive(Debug, Clone, Copy)]
pub struct CursorInput<'a> {
    /// The window has keyboard focus.
    pub focus: bool,
    /// The engine reports an effective mouse lock.
    pub locked: bool,
    /// `UserInputService.MouseIconEnabled`.
    pub icon_enabled: bool,
    /// `UserInputService.OverrideMouseIconBehavior`.
    pub override_behavior: MouseIconOverride,
    /// `UserInputService.MouseIcon`.
    pub user_input_icon: &'a str,
    /// `Player:GetMouse().Icon`; takes precedence when non-empty.
    pub player_mouse_icon: &'a str,
    /// A player `TextBox` holds keyboard focus.
    pub text_box_focused: bool,
}

/// Chooses the cursor image and visibility for the current state.
///
/// Precedence: an unfocused window shows the platform arrow; `ForceHide` and
/// `ForceShow` override everything else; a locked pointer hides the cursor
/// unless `ForceShow`; `MouseIconEnabled` hides it otherwise. `Mouse.Icon`
/// wins over `UserInputService.MouseIcon` when both are non-empty. A focused
/// `TextBox` with no explicit icon shows the platform I-beam.
pub fn cursor_choice(input: &CursorInput<'_>) -> CursorChoice {
    if !input.focus {
        return CursorChoice::System(CursorIcon::Default);
    }
    let visible = match input.override_behavior {
        MouseIconOverride::ForceHide => false,
        MouseIconOverride::ForceShow => true,
        MouseIconOverride::None => !input.locked && input.icon_enabled,
    };
    if !visible {
        return CursorChoice::Hidden;
    }
    let icon = if input.player_mouse_icon.is_empty() {
        input.user_input_icon
    } else {
        input.player_mouse_icon
    };
    if icon.is_empty() {
        return CursorChoice::System(if input.text_box_focused {
            CursorIcon::Text
        } else {
            CursorIcon::Default
        });
    }
    CursorChoice::Custom {
        asset: icon.to_owned(),
        fallback: system_cursor_for(icon).unwrap_or(CursorIcon::Default),
    }
}

/// Maps a known content cursor to an equivalent platform cursor.
///
/// The names are the package content names the default PlayerScripts set on
/// `Mouse.Icon`; anything else is a custom content image.
pub fn system_cursor_for(asset: &str) -> Option<CursorIcon> {
    let name = file_name(asset).to_ascii_lowercase();
    let cursor = if name.contains("ibeam") || name.contains("text") {
        CursorIcon::Text
    } else if name.contains("arrowfar") || name.contains("arrow") {
        CursorIcon::Default
    } else if name.contains("cross") {
        CursorIcon::Crosshair
    } else if name.contains("pointinghand") || name.contains("hand") {
        CursorIcon::Pointer
    } else if name.contains("sizens") || name.contains("resizens") || name.contains("resizeupdown")
    {
        CursorIcon::NsResize
    } else if name.contains("sizeew")
        || name.contains("resizeew")
        || name.contains("resizeleftright")
    {
        CursorIcon::EwResize
    } else if name.contains("resizenwse") {
        CursorIcon::NwseResize
    } else if name.contains("resizenesw") {
        CursorIcon::NeswResize
    } else if name.contains("zoom") {
        CursorIcon::ZoomIn
    } else if name.contains("orbit") || name.contains("track") {
        CursorIcon::Grab
    } else if name.contains("wait") || name.contains("busy") {
        CursorIcon::Wait
    } else if name.contains("notallowed") || name.contains("forbidden") {
        CursorIcon::NotAllowed
    } else if name.contains("move") {
        CursorIcon::Move
    } else {
        return None;
    };
    Some(cursor)
}

/// The hotspot of a custom content cursor, in image pixels.
///
/// Arrow and hand cursors point from their top-left pixel; cross, I-beam,
/// camera and zoom cursors are centred. The package images carry no hotspot
/// metadata, so the name decides.
pub fn cursor_hotspot(asset: &str, width: u16, height: u16) -> (u16, u16) {
    let max_x = width.saturating_sub(1);
    let max_y = height.saturating_sub(1);
    let name = file_name(asset).to_ascii_lowercase();
    if name.contains("ibeam")
        || name.contains("cross")
        || name.contains("camera")
        || name.contains("zoom")
    {
        ((width / 2).min(max_x), (height / 2).min(max_y))
    } else {
        (0, 0)
    }
}

/// The last path component of a content reference, without a query string.
fn file_name(asset: &str) -> &str {
    let path = asset.split(['?', '#']).next().unwrap_or(asset);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The IME state the window presents for the focused text box.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImeState {
    allowed: bool,
    composition: Option<String>,
}

impl ImeState {
    /// Whether IME input is currently allowed.
    pub fn allowed(&self) -> bool {
        self.allowed
    }

    /// The pre-edit composition text, when the platform reported one.
    pub fn composition(&self) -> Option<&str> {
        self.composition.as_deref()
    }

    /// Whether a `TextBox` should receive IME events.
    pub fn desired_allowed(window_focused: bool, text_box_focused: bool) -> bool {
        window_focused && text_box_focused
    }

    /// Applies the desired allowance; returns whether it changed.
    pub fn set_allowed(&mut self, allowed: bool) -> bool {
        if self.allowed == allowed {
            return false;
        }
        self.allowed = allowed;
        if !allowed {
            self.composition = None;
        }
        true
    }

    /// Records `Ime::Preedit`; returns whether the composition is non-empty.
    pub fn preedit(&mut self, text: &str) -> bool {
        if text.is_empty() {
            self.composition = None;
            false
        } else {
            self.composition = Some(text.to_owned());
            true
        }
    }

    /// Records `Ime::Commit` and returns the committed text to deliver.
    ///
    /// Empty commits are dropped: they only conclude a composition.
    pub fn commit(&mut self, text: &str) -> Option<String> {
        self.composition = None;
        if text.is_empty() {
            None
        } else {
            Some(text.to_owned())
        }
    }

    /// Clears the composition after a focus loss or `Ime::Disabled`.
    pub fn cancel_composition(&mut self) {
        self.composition = None;
    }
}

/// Normalises pasted clipboard text for a `TextBox`.
///
/// CRLF and lone CR become LF, so the same paste produces the same text on
/// every platform. Empty text is not delivered because a focused `TextBox`
/// already ignores an empty composition.
pub fn normalize_pasted_text(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// The side of the window icon.
pub const APP_ICON_SIZE: u32 = 64;

/// Draws the rustblox window icon as an RGBA8 buffer.
///
/// The mark is an isometric block in rust tones: a rust-orange top face, a
/// darker left face and a deep right face on a transparent field. It is drawn
/// here so the repository ships no image asset and uses no Roblox trade dress.
pub fn brand_icon_rgba(size: u32) -> Vec<u8> {
    let size = size.max(1);
    let centre = (size as f32 - 1.0) / 2.0;
    let radius = size as f32 * 0.44;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 - centre;
            let py = y as f32 - centre;
            // A hexagon: |x| <= radius, and the top/bottom edges slope in.
            let inside = px.abs() <= radius
                && py.abs() <= radius * 0.866
                && px.abs() <= radius - (py.abs() * 0.577);
            if !inside {
                continue;
            }
            // Three faces meet at the centre: top, lower-left, lower-right.
            let (r, g, b) = if py <= -px.abs() * 0.577 {
                (0xF2, 0xA2, 0x5C)
            } else if px < 0.0 {
                (0xC9, 0x6A, 0x33)
            } else {
                (0x8F, 0x45, 0x20)
            };
            let index = ((y * size + x) * 4) as usize;
            rgba[index] = r;
            rgba[index + 1] = g;
            rgba[index + 2] = b;
            rgba[index + 3] = 0xFF;
        }
    }
    rgba
}

/// Builds the winit window icon, when the platform accepts it.
pub fn brand_icon() -> Option<winit::window::Icon> {
    winit::window::Icon::from_rgba(brand_icon_rgba(APP_ICON_SIZE), APP_ICON_SIZE, APP_ICON_SIZE)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{
        CursorChoice, CursorInput, ImeState, LockTarget, Modifiers, MouseIconOverride,
        WindowCommand, WindowMode, brand_icon_rgba, clamped_physical_position, cursor_choice,
        cursor_hotspot, ime_cursor_anchor, lock_anchor, lock_plan, logical_viewport,
        normalize_pasted_text, sanitize_scale_factor, system_cursor_for, window_command,
    };
    use rbx_math::Vector2;
    use winit::dpi::{PhysicalPosition, PhysicalSize};
    use winit::keyboard::KeyCode;
    use winit::window::CursorIcon;

    fn input<'a>(user_icon: &'a str, player_icon: &'a str) -> CursorInput<'a> {
        CursorInput {
            focus: true,
            locked: false,
            icon_enabled: true,
            override_behavior: MouseIconOverride::None,
            user_input_icon: user_icon,
            player_mouse_icon: player_icon,
            text_box_focused: false,
        }
    }

    #[test]
    fn fractional_scaling_keeps_logical_pixels_fractional() {
        assert_eq!(
            logical_viewport(PhysicalSize::new(1600, 900), 1.25),
            Vector2::new(1280.0, 720.0)
        );
        assert_eq!(
            logical_viewport(PhysicalSize::new(1601, 900), 1.25),
            Vector2::new(1280.8, 720.0)
        );
        assert_eq!(
            logical_viewport(PhysicalSize::new(1000, 1000), 1.5),
            Vector2::new(666.6667, 666.6667)
        );
        assert_eq!(
            logical_viewport(PhysicalSize::new(0, 0), 1.0),
            Vector2::new(1.0, 1.0)
        );
        assert_eq!(
            logical_viewport(PhysicalSize::new(100, 100), f64::NAN),
            Vector2::new(100.0, 100.0)
        );
    }

    #[test]
    fn a_physical_warp_stays_inside_the_window() {
        assert_eq!(
            clamped_physical_position(Vector2::new(-10.0, 999.0), 2.0, PhysicalSize::new(800, 600)),
            PhysicalPosition::new(0.0, 599.0)
        );
        assert_eq!(
            clamped_physical_position(Vector2::new(12.5, 7.5), 2.0, PhysicalSize::new(800, 600)),
            PhysicalPosition::new(25.0, 15.0)
        );
    }

    #[test]
    fn ime_anchor_sits_at_the_bottom_of_the_box() {
        let (anchor, size) = ime_cursor_anchor(
            Vector2::new(10.0, 20.0),
            Vector2::new(100.0, 16.0),
            2.0,
            PhysicalSize::new(800, 600),
        );
        assert_eq!(anchor, PhysicalPosition::new(20.0, 72.0));
        assert_eq!(size, PhysicalSize::new(200, 32));
    }

    #[test]
    fn fullscreen_toggles_between_windowed_and_borderless() {
        assert_eq!(WindowMode::Windowed.toggled(), WindowMode::Fullscreen);
        assert_eq!(WindowMode::Fullscreen.toggled(), WindowMode::Windowed);
        assert!(WindowMode::Windowed.fullscreen().is_none());
        assert!(WindowMode::Fullscreen.fullscreen().is_some());
        assert!(!WindowMode::Windowed.is_fullscreen());
        assert!(WindowMode::Fullscreen.is_fullscreen());
    }

    #[test]
    fn fullscreen_and_clipboard_shortcuts_are_recognised() {
        assert_eq!(
            window_command(KeyCode::F11, Modifiers::default()),
            Some(WindowCommand::ToggleFullscreen)
        );
        assert_eq!(
            window_command(
                KeyCode::Enter,
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                }
            ),
            Some(WindowCommand::ToggleFullscreen)
        );
        assert_eq!(
            window_command(
                KeyCode::KeyV,
                Modifiers {
                    control: true,
                    ..Modifiers::default()
                }
            ),
            Some(WindowCommand::PasteText)
        );
        assert_eq!(
            window_command(
                KeyCode::KeyC,
                Modifiers {
                    meta: true,
                    ..Modifiers::default()
                }
            ),
            Some(WindowCommand::CopyText)
        );
        assert_eq!(window_command(KeyCode::Enter, Modifiers::default()), None);
        assert_eq!(
            window_command(
                KeyCode::KeyV,
                Modifiers {
                    control: true,
                    alt: true,
                    ..Modifiers::default()
                }
            ),
            None
        );
    }

    #[test]
    fn cursor_visibility_follows_lock_focus_and_overrides() {
        let mut cursor = input("", "");
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::System(CursorIcon::Default)
        );
        cursor.locked = true;
        assert_eq!(cursor_choice(&cursor), CursorChoice::Hidden);
        cursor.override_behavior = MouseIconOverride::ForceShow;
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::System(CursorIcon::Default)
        );
        cursor.override_behavior = MouseIconOverride::ForceHide;
        cursor.locked = false;
        assert_eq!(cursor_choice(&cursor), CursorChoice::Hidden);
        cursor.override_behavior = MouseIconOverride::None;
        cursor.icon_enabled = false;
        assert_eq!(cursor_choice(&cursor), CursorChoice::Hidden);
        cursor.icon_enabled = true;
        cursor.focus = false;
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::System(CursorIcon::Default)
        );
    }

    #[test]
    fn player_mouse_icon_wins_over_the_service_icon() {
        let mut cursor = input(
            "rbxasset://textures/Cursors/KeyboardMouse/ArrowCursor.png",
            "rbxasset://textures/Cursors/KeyboardMouse/IBeamCursor.png",
        );
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::Custom {
                asset: "rbxasset://textures/Cursors/KeyboardMouse/IBeamCursor.png".to_owned(),
                fallback: CursorIcon::Text,
            }
        );
        cursor.player_mouse_icon = "";
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::Custom {
                asset: "rbxasset://textures/Cursors/KeyboardMouse/ArrowCursor.png".to_owned(),
                fallback: CursorIcon::Default,
            }
        );
        cursor.user_input_icon = "";
        cursor.text_box_focused = true;
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::System(CursorIcon::Text)
        );
    }

    #[test]
    fn unknown_cursor_content_becomes_a_custom_cursor() {
        let cursor = input("rbxasset://textures/Cursors/custom.png", "");
        assert_eq!(
            cursor_choice(&cursor),
            CursorChoice::Custom {
                asset: "rbxasset://textures/Cursors/custom.png".to_owned(),
                fallback: CursorIcon::Default,
            }
        );
        let known = input(
            "rbxasset://textures/Cursors/KeyboardMouse/IBeamCursor.png",
            "",
        );
        assert_eq!(
            cursor_choice(&known),
            CursorChoice::Custom {
                asset: "rbxasset://textures/Cursors/KeyboardMouse/IBeamCursor.png".to_owned(),
                fallback: CursorIcon::Text,
            }
        );
        assert_eq!(
            system_cursor_for("rbxasset://textures/Cursors/KeyboardMouse/ArrowFarCursor.png"),
            Some(CursorIcon::Default)
        );
        assert_eq!(
            system_cursor_for("rbxasset://textures/Cursors/CrossMouseIcon.png"),
            Some(CursorIcon::Crosshair)
        );
        assert_eq!(
            system_cursor_for("rbxasset://textures/Cursors/unknown.png"),
            None
        );
    }

    #[test]
    fn custom_cursor_hotspots_follow_the_cursor_kind() {
        assert_eq!(cursor_hotspot("ArrowCursor.png", 32, 32), (0, 0));
        assert_eq!(cursor_hotspot("IBeamCursor.png", 32, 32), (16, 16));
        assert_eq!(cursor_hotspot("CrossMouseIcon.png", 32, 32), (16, 16));
        assert_eq!(cursor_hotspot("mouseIconCameraOrbit.png", 64, 64), (32, 32));
        assert_eq!(cursor_hotspot("x.png", 0, 0), (0, 0));
    }

    #[test]
    fn a_lock_centre_warps_to_the_middle_and_a_release_restores() {
        let window = PhysicalSize::new(800, 600);
        let plan = lock_plan(
            true,
            LockTarget::Center,
            Vector2::new(0.0, 0.0),
            2.0,
            window,
        );
        assert_eq!(plan.warp, Some(PhysicalPosition::new(400.0, 300.0)));
        assert!(plan.grab.is_some());
        let plan = lock_plan(
            false,
            LockTarget::Center,
            Vector2::new(100.0, 50.0),
            2.0,
            window,
        );
        assert_eq!(plan.warp, Some(PhysicalPosition::new(200.0, 100.0)));
        assert!(plan.grab.is_none());
        assert_eq!(
            lock_anchor(LockTarget::Current(Vector2::new(10.0, 20.0)), 1.0, window),
            PhysicalPosition::new(10.0, 20.0)
        );
    }

    #[test]
    fn ime_composition_is_cleared_by_commit_and_focus_loss() {
        let mut ime = ImeState::default();
        assert!(!ime.allowed());
        assert!(ime.set_allowed(true));
        assert!(ime.allowed());
        assert!(!ime.set_allowed(true));
        assert!(ime.preedit("にほ"));
        assert_eq!(ime.composition(), Some("にほ"));
        assert_eq!(ime.commit("日本"), Some("日本".to_owned()));
        assert_eq!(ime.composition(), None);
        assert_eq!(ime.commit(""), None);
        assert!(ime.preedit("x"));
        ime.cancel_composition();
        assert_eq!(ime.composition(), None);
        assert!(ime.set_allowed(false));
        assert!(!ime.allowed());
        assert!(!ImeState::desired_allowed(false, true));
        assert!(!ImeState::desired_allowed(true, false));
        assert!(ImeState::desired_allowed(true, true));
    }

    #[test]
    fn pasted_text_normalises_line_endings() {
        assert_eq!(normalize_pasted_text("a\r\nb"), Some("a\nb".to_owned()));
        assert_eq!(normalize_pasted_text("a\rb"), Some("a\nb".to_owned()));
        assert_eq!(normalize_pasted_text(""), None);
        assert_eq!(sanitize_scale_factor(-1.0), 1.0);
    }

    #[test]
    fn the_brand_icon_has_transparent_corners_and_an_opaque_centre() {
        let rgba = brand_icon_rgba(64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        let corner = 0;
        assert_eq!(rgba[corner + 3], 0);
        let centre = (32 * 64 + 32) * 4;
        assert_eq!(rgba[centre + 3], 0xFF);
        let top = (10 * 64 + 32) * 4;
        assert_eq!(rgba[top + 3], 0xFF);
    }
}
