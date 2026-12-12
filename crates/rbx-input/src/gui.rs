//! The GUI layer boundary.
//!
//! The renderer owns hit-test geometry and the `GuiObject` tree. The input
//! subsystem owns the layer order and the sink decision. A host implements
//! [`GuiHitTest`] to supply an ordered, front-most-first hit list in GUI space
//! and to receive the GUI-layer deliveries the input subsystem sequences.

use rbx_math::{Rect, Vector2};

use crate::enums::{InputSink, UserInputType};
use crate::object::InputObject;

/// An opaque identity for one `GuiObject` that participates in hit testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct GuiTargetId(u64);

impl GuiTargetId {
    /// Wraps a host-assigned identity.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The host-assigned value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The direction of one gamepad GUI-navigation move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GuiNavigationDirection {
    /// No direction: a script selection change, a cleared selection or an
    /// automatic selection.
    #[default]
    None,
    /// Upward.
    Up,
    /// Downward.
    Down,
    /// Leftward.
    Left,
    /// Rightward.
    Right,
}

impl GuiNavigationDirection {
    /// The item name as script sees it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    /// The pinned `GuiNavigationDirection` item value.
    pub const fn value(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Up => 1,
            Self::Down => 2,
            Self::Left => 3,
            Self::Right => 4,
        }
    }
}

/// How gamepad selection leaves a `SelectionGroup`.
///
/// The numeric values are the pinned `SelectionBehavior` item values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum SelectionBehavior {
    /// Prefer targets inside the group, but leave it when none is suitable.
    #[default]
    Escape = 0,
    /// Confine the selection to the group.
    Stop = 1,
}

/// The pointer that produced a hit test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuiPointer {
    /// The pointer position in GUI space (full-window position minus the
    /// top-left GUI inset).
    pub position: Vector2,
    /// Whether a mouse or a touch contact produced the query.
    pub kind: GuiPointerKind,
}

/// The device class behind a [`GuiPointer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuiPointerKind {
    /// Mouse input.
    Mouse,
    /// A touch contact.
    Touch,
}

/// One `GuiObject` in an ordered hit list.
///
/// The fields are the input-relevant properties of the object; presentation
/// and geometry stay with the GUI subsystem. The hit list is front-most first.
#[derive(Debug, Clone, PartialEq)]
pub struct GuiTarget {
    /// The object identity.
    pub id: GuiTargetId,
    /// The identity of the owning `ScreenGui` or other layer, used by the
    /// gesture-processing rule to require a handler in the same layer.
    pub screen_gui: u64,
    /// The object's `InputSink` property.
    pub input_sink: InputSink,
    /// The legacy `Active` property; true also sinks every pointer input.
    pub active: bool,
    /// `GuiObject.Interactable`; false disables the `Activate` sink.
    pub interactable: bool,
    /// Whether the object is a `GuiButton`.
    pub is_button: bool,
    /// Whether the object is a `TextBox`.
    pub is_text_box: bool,
    /// Whether a `TextBox` accepts multiple lines.
    pub multiline: bool,
    /// Whether the object scrolls with the wheel (`ScrollingFrame`).
    pub wheel_scrollable: bool,
    /// Whether a visible `GuiButton` has `Modal = true`.
    pub modal: bool,
    /// Whether the object has at least one connected gesture handler
    /// (`TouchTap`, `TouchLongPress`, `TouchDrag`, `TouchSwipe`, `TouchPan`,
    /// `TouchPinch` or `TouchRotate`).
    pub gesture_handler: bool,
    /// `GuiObject.Selectable`. Only a selectable object can be selected by
    /// gamepad navigation.
    pub selectable: bool,
    /// `GuiObject.SelectionOrder`. Lower values are selected first when
    /// selection starts; it does not affect directional navigation.
    pub selection_order: i32,
    /// Whether this object is a `SelectionGroup` root.
    pub selection_group: bool,
    /// The enclosing `SelectionGroup` roots, innermost first. An object that
    /// is a group includes itself, so the innermost entry is the group whose
    /// behavior governs a move away from the object.
    pub selection_groups: Vec<GuiTargetId>,
    /// `GuiObject.NextSelectionUp`, resolved to a target identity.
    pub next_selection_up: Option<GuiTargetId>,
    /// `GuiObject.NextSelectionDown`.
    pub next_selection_down: Option<GuiTargetId>,
    /// `GuiObject.NextSelectionLeft`.
    pub next_selection_left: Option<GuiTargetId>,
    /// `GuiObject.NextSelectionRight`.
    pub next_selection_right: Option<GuiTargetId>,
    /// The governing group's `SelectionBehaviorUp`; ignored without a group.
    pub selection_behavior_up: SelectionBehavior,
    /// The governing group's `SelectionBehaviorDown`.
    pub selection_behavior_down: SelectionBehavior,
    /// The governing group's `SelectionBehaviorLeft`.
    pub selection_behavior_left: SelectionBehavior,
    /// The governing group's `SelectionBehaviorRight`.
    pub selection_behavior_right: SelectionBehavior,
}

impl Default for GuiTarget {
    fn default() -> Self {
        Self {
            id: GuiTargetId::default(),
            screen_gui: 0,
            input_sink: InputSink::None,
            active: false,
            interactable: true,
            is_button: false,
            is_text_box: false,
            multiline: false,
            wheel_scrollable: false,
            modal: false,
            gesture_handler: false,
            selectable: false,
            selection_order: 0,
            selection_group: false,
            selection_groups: Vec::new(),
            next_selection_up: None,
            next_selection_down: None,
            next_selection_left: None,
            next_selection_right: None,
            selection_behavior_up: SelectionBehavior::Escape,
            selection_behavior_down: SelectionBehavior::Escape,
            selection_behavior_left: SelectionBehavior::Escape,
            selection_behavior_right: SelectionBehavior::Escape,
        }
    }
}

impl GuiTarget {
    /// The sink this object applies to a pointer input.
    ///
    /// `Active = true` behaves as [`InputSink::All`]. `Interactable = false`
    /// disables the `Activate` part but not an explicit `All`.
    pub fn effective_sink(&self) -> InputSink {
        if self.active || self.input_sink == InputSink::All {
            InputSink::All
        } else if self.input_sink == InputSink::Activate && self.interactable {
            InputSink::Activate
        } else {
            InputSink::None
        }
    }
}

/// One selectable object and its geometry for gamepad navigation.
#[derive(Debug, Clone, PartialEq)]
pub struct GuiNavigationTarget {
    /// The object and its selection properties.
    pub target: GuiTarget,
    /// The object's unrotated screen rectangle in GUI space.
    pub rect: Rect,
}

impl GuiNavigationTarget {
    /// The centre of the object in GUI space.
    pub fn center(&self) -> Vector2 {
        (self.rect.min() + self.rect.max()) * 0.5
    }
}

/// A synchronous observer of the GUI-layer sequence.
///
/// The input service calls the observer from inside a dispatch, before the
/// corresponding `ContextActionService` and `UserInputService` events. A host
/// uses this to deliver `GuiObject` script signals in the spec's per-event
/// order. Implementations must not re-enter the input service; script handlers
/// that mutate service state reuse the queued-mutation rule of section 3.13.7.
pub trait GuiLayerObserver {
    /// One pointer hit test, with the front-most-first result.
    fn observe_hit_test(&mut self, _pointer: GuiPointer, _hits: &[GuiTarget]) {}

    /// One GUI-layer action, in delivery order.
    fn observe_delivery(&mut self, _delivery: &GuiDelivery<'_>) {}
}

/// One GUI-layer action, delivered in the order the input subsystem defines.
#[derive(Debug, Clone)]
pub enum GuiDelivery<'a> {
    /// Deliver `GuiObject.InputBegan` to the target.
    InputBegan {
        /// The target object.
        target: &'a GuiTarget,
        /// The live input object.
        input: &'a InputObject,
    },
    /// Deliver `GuiObject.InputChanged` to the target.
    InputChanged {
        /// The target object.
        target: &'a GuiTarget,
        /// The live input object.
        input: &'a InputObject,
    },
    /// Deliver `GuiObject.InputEnded` to the target.
    InputEnded {
        /// The target object.
        target: &'a GuiTarget,
        /// The live input object.
        input: &'a InputObject,
    },
    /// Deliver the button-specific `MouseButton1Down`/`MouseButton2Down`
    /// event.
    ButtonDown {
        /// The button.
        target: &'a GuiTarget,
        /// The script-visible mouse button type.
        button: UserInputType,
        /// The pointer position in GUI space.
        position: Vector2,
    },
    /// Deliver the button-specific `MouseButton1Up`/`MouseButton2Up` event.
    ButtonUp {
        /// The button.
        target: &'a GuiTarget,
        /// The script-visible mouse button type.
        button: UserInputType,
        /// The pointer position in GUI space.
        position: Vector2,
    },
    /// Deliver the button-specific `MouseButton1Click`/`MouseButton2Click`
    /// event.
    ButtonClicked {
        /// The button.
        target: &'a GuiTarget,
        /// The script-visible mouse button type.
        button: UserInputType,
    },
    /// Deliver `GuiButton.Activated`.
    ButtonActivated {
        /// The button.
        target: &'a GuiTarget,
        /// The live activation input.
        input: &'a InputObject,
        /// The rapid-click count; the first activation in a window is `0`.
        click_count: u32,
    },
    /// Deliver `GuiButton.SecondaryActivated`.
    SecondaryActivated {
        /// The button.
        target: &'a GuiTarget,
        /// The live activation input.
        input: &'a InputObject,
    },
    /// Deliver composed or IME text to the focused `TextBox`.
    TextInput {
        /// The focused text box.
        target: &'a GuiTarget,
        /// The composed text.
        text: &'a str,
    },
    /// Repeat one keyboard edit in the focused `TextBox`.
    ///
    /// The input object is a fresh press used only for its key code; no
    /// script-visible `InputBegan` is dispatched for an auto-repeat.
    KeyRepeat {
        /// The focused text box.
        target: &'a GuiTarget,
        /// The key being repeated.
        input: &'a InputObject,
    },
    /// Deliver `TextBox.Focused` and update its visual focus state.
    TextBoxFocused {
        /// The text box gaining focus.
        target: &'a GuiTarget,
    },
    /// Deliver `TextBox.FocusLost` and update its visual focus state.
    TextBoxFocusReleased {
        /// The text box losing focus.
        text_box: GuiTargetId,
        /// Whether the release was caused by Enter on a single-line box.
        enter_pressed: bool,
        /// The input that caused the release, when one did.
        input: Option<&'a InputObject>,
    },
    /// A gamepad-navigation selection change.
    ///
    /// The host updates `GuiService.SelectedObject`, fires `SelectionLost` on
    /// `previous` and `SelectionGained` on `next`, both with `direction`.
    SelectionChanged {
        /// The object that lost the selection.
        previous: Option<&'a GuiTarget>,
        /// The object that gained the selection.
        next: Option<&'a GuiTarget>,
        /// The movement direction; `None` for a cleared or automatic
        /// selection.
        direction: GuiNavigationDirection,
    },
}

/// The GUI layer supplied by the renderer and DOM integration.
///
/// Hit testing must include every enabled, visible, hittable object whose
/// rendered area contains the point, front-most first, and exclude clipped and
/// invisible objects. The sink decision uses [`GuiTarget::effective_sink`].
pub trait GuiHitTest {
    /// Returns the ordered hit list for a pointer position in GUI space.
    fn hit_test(&mut self, pointer: GuiPointer) -> Vec<GuiTarget>;

    /// Returns every visible, selectable object for gamepad navigation, in a
    /// stable tree/paint order. The default has no navigation candidates.
    fn navigation_targets(&mut self) -> Vec<GuiNavigationTarget> {
        Vec::new()
    }

    /// Delivers one GUI-layer action.
    fn deliver(&mut self, delivery: GuiDelivery<'_>);

    /// Whether core UI (top bar, menu, chat) claims this input before player
    /// GUI. The default claims nothing.
    fn core_ui_consumes(&mut self, _input: &InputObject) -> bool {
        false
    }

    /// Whether core UI currently owns keyboard focus. The default is false.
    fn core_ui_has_keyboard_focus(&mut self) -> bool {
        false
    }

    /// Whether a visible `GuiButton` with `Modal = true` exists in an enabled
    /// layer. The default is false.
    fn has_modal_button(&self) -> bool {
        false
    }
}

/// A GUI layer with no objects.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGui;

impl GuiHitTest for NoGui {
    fn hit_test(&mut self, _pointer: GuiPointer) -> Vec<GuiTarget> {
        Vec::new()
    }

    fn deliver(&mut self, _delivery: GuiDelivery<'_>) {}
}

/// The 3D world input layer (for example `ClickDetector` and `DragDetector`).
///
/// The world layer runs after `ContextActionService` and before
/// `UserInputService`; accepting an input marks it processed for
/// `UserInputService` and skips nothing else, because it is the last layer
/// that can claim an input.
pub trait WorldInput {
    /// Returns true when the world handles this input phase.
    fn world_consumes(&mut self, _input: &InputObject) -> bool {
        false
    }
}
