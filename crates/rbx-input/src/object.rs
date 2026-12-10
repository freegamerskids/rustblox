//! The script-visible `InputObject`.
//!
//! An [`InputObject`] is a handle to one shared, mutable record. Cloning the
//! handle does not copy the record: every clone observes the same live
//! properties, and a script that keeps an object from `InputBegan` sees the
//! later `Change` and `End` updates of the same logical input.

use std::cell::RefCell;
use std::rc::Rc;

use rbx_math::Vector3;

use crate::enums::{InputObjectProperty, KeyCode, UserInputState, UserInputType};

#[derive(Debug, Clone)]
struct InputObjectData {
    user_input_type: UserInputType,
    key_code: KeyCode,
    user_input_state: UserInputState,
    position: Vector3,
    delta: Vector3,
}

/// The script-visible `InputObject` for one logical input.
///
/// Identity is shared: two handles are the same input exactly when they point
/// at the same record. A logical input reuses one object for every phase it
/// produces; a new press, contact or connection creates a new object.
#[derive(Debug, Clone)]
pub struct InputObject {
    data: Rc<RefCell<InputObjectData>>,
}

impl InputObject {
    /// Creates an engine-owned input object.
    pub(crate) fn fresh(
        user_input_type: UserInputType,
        key_code: KeyCode,
        user_input_state: UserInputState,
        position: Vector3,
        delta: Vector3,
    ) -> Self {
        Self {
            data: Rc::new(RefCell::new(InputObjectData {
                user_input_type,
                key_code,
                user_input_state,
                position,
                delta,
            })),
        }
    }

    /// Creates the synthetic `None`/`None` cancellation object.
    pub(crate) fn cancellation() -> Self {
        Self::fresh(
            UserInputType::None,
            KeyCode::None,
            UserInputState::Cancel,
            Vector3::ZERO,
            Vector3::ZERO,
        )
    }

    /// The source class of this input. It never changes after creation.
    pub fn user_input_type(&self) -> UserInputType {
        self.data.borrow().user_input_type
    }

    /// The physical key or gamepad control, or [`KeyCode::None`] for mouse,
    /// wheel and touch inputs. It never changes after creation.
    pub fn key_code(&self) -> KeyCode {
        self.data.borrow().key_code
    }

    /// The state of this dispatch.
    pub fn user_input_state(&self) -> UserInputState {
        self.data.borrow().user_input_state
    }

    /// The position or axis value, in GUI space for mouse and touch inputs.
    pub fn position(&self) -> Vector3 {
        self.data.borrow().position
    }

    /// The change since the previous event of this logical input.
    pub fn delta(&self) -> Vector3 {
        self.data.borrow().delta
    }

    /// Whether two handles refer to the same logical input.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.data, &other.data)
    }

    /// Script property write of `UserInputType`.
    ///
    /// The engine's value is authoritative and overwrites this on the next
    /// update; a script-written value never affects matching, hit testing or
    /// engine state.
    pub fn set_user_input_type(&self, value: UserInputType) {
        self.data.borrow_mut().user_input_type = value;
    }

    /// Script property write of `KeyCode`.
    ///
    /// The engine's value is authoritative and overwrites this on the next
    /// update.
    pub fn set_key_code(&self, value: KeyCode) {
        self.data.borrow_mut().key_code = value;
    }

    /// Script property write of `UserInputState`.
    ///
    /// The engine's value is authoritative and overwrites this on the next
    /// update.
    pub fn set_user_input_state(&self, value: UserInputState) {
        self.data.borrow_mut().user_input_state = value;
    }

    /// Script property write of `Position`.
    ///
    /// The engine's value is authoritative and overwrites this on the next
    /// update.
    pub fn set_position(&self, value: Vector3) {
        self.data.borrow_mut().position = value;
    }

    /// Script property write of `Delta`.
    ///
    /// The engine's value is authoritative and overwrites this on the next
    /// update.
    pub fn set_delta(&self, value: Vector3) {
        self.data.borrow_mut().delta = value;
    }

    /// Applies an engine update and reports the properties whose values
    /// actually changed, in the canonical `Position`, `Delta`,
    /// `UserInputState` order.
    ///
    /// `None` leaves a property unchanged. The caller turns each returned
    /// property into a `Changed` and per-property changed signal before the
    /// layer events of the phase are delivered.
    pub(crate) fn update(
        &self,
        position: Option<Vector3>,
        delta: Option<Vector3>,
        state: Option<UserInputState>,
    ) -> Vec<InputObjectProperty> {
        let mut data = self.data.borrow_mut();
        let mut changed = Vec::with_capacity(3);
        if let Some(position) = position
            && data.position != position
        {
            data.position = position;
            changed.push(InputObjectProperty::Position);
        }
        if let Some(delta) = delta
            && data.delta != delta
        {
            data.delta = delta;
            changed.push(InputObjectProperty::Delta);
        }
        if let Some(state) = state
            && data.user_input_state != state
        {
            data.user_input_state = state;
            changed.push(InputObjectProperty::UserInputState);
        }
        changed
    }
}

impl PartialEq for InputObject {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other)
    }
}

impl Eq for InputObject {}

impl std::hash::Hash for InputObject {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(Rc::as_ptr(&self.data), state);
    }
}
