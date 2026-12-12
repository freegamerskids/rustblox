//! `ContextActionService`: bindings, stack order and participant traversal.
//!
//! Handlers are direct engine callbacks, not signals. They run synchronously
//! during dispatch, regardless of the script signal behaviour. The service
//! keeps one participant list per in-progress discrete input so `Begin` and
//! `End` stay paired, and sends a synthetic `Cancel` object when an owner is
//! unbound or stolen.

use rbx_math::Vector2;

use crate::enums::{
    ContextActionPriority, ContextActionResult, KeyCode, UserInputState, UserInputType,
};
use crate::object::InputObject;

/// One entry of a binding's input set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionInput {
    /// A keyboard or gamepad key code; the input type must also be
    /// compatible.
    Key(KeyCode),
    /// A `UserInputType` wildcard or mouse-button selector.
    UserInput(UserInputType),
}

impl ActionInput {
    /// A key-code entry.
    pub const fn key(code: KeyCode) -> Self {
        Self::Key(code)
    }

    /// A user-input-type entry.
    pub const fn user_input(input_type: UserInputType) -> Self {
        Self::UserInput(input_type)
    }

    /// Whether this entry matches the input's type and key code.
    pub fn matches(&self, input: &InputObject) -> bool {
        let input_type = input.user_input_type();
        let key_code = input.key_code();
        match *self {
            Self::Key(code) => {
                if code == KeyCode::None {
                    false
                } else if code.is_keyboard() {
                    input_type == UserInputType::Keyboard && key_code == code
                } else if code.is_gamepad() {
                    input_type.is_gamepad() && key_code == code
                } else {
                    false
                }
            }
            Self::UserInput(wanted) => match wanted {
                UserInputType::None => false,
                UserInputType::Keyboard => input_type == UserInputType::Keyboard,
                UserInputType::MouseMovement => input_type == UserInputType::MouseMovement,
                UserInputType::MouseWheel => input_type == UserInputType::MouseWheel,
                UserInputType::MouseButton1 => input_type == UserInputType::MouseButton1,
                UserInputType::MouseButton2 => input_type == UserInputType::MouseButton2,
                UserInputType::MouseButton3 => input_type == UserInputType::MouseButton3,
                UserInputType::Touch => input_type == UserInputType::Touch,
                wanted if wanted.is_gamepad() => input_type == wanted,
                wanted => input_type == wanted,
            },
        }
    }
}

/// The arguments of one `ContextActionService` handler call.
#[derive(Debug)]
pub struct ActionCall<'a> {
    /// The action name.
    pub action_name: &'a str,
    /// The phase of this call.
    pub input_state: UserInputState,
    /// The live input object, or the synthetic `None`/`None` cancellation
    /// object when `input_state` is `Cancel`.
    pub input_object: &'a InputObject,
}

/// A `ContextActionService` handler.
pub type ActionHandler = Box<dyn FnMut(&ActionCall<'_>) -> ContextActionResult>;

/// An inspection record for one binding.
#[derive(Debug)]
pub struct BoundActionInfo<'a> {
    /// The action name.
    pub name: &'a str,
    /// The binding priority; higher runs first.
    pub priority: i32,
    /// The bound input set.
    pub inputs: &'a [ActionInput],
    /// Whether the binding requested a touch button.
    pub create_touch_button: bool,
    /// The created touch button, if any.
    pub touch_button: Option<TouchButtonId>,
}

/// An opaque identity of a created touch button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TouchButtonId(u64);

impl TouchButtonId {
    /// The numeric identity.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The presentation state of one `ContextActionService` touch button.
#[derive(Debug, Clone, PartialEq)]
pub struct TouchButtonInfo {
    /// The button identity.
    pub id: TouchButtonId,
    /// The owning action.
    pub action_name: String,
    /// `ContextActionService:SetTitle` value.
    pub title: String,
    /// `ContextActionService:SetDescription` value.
    pub description: String,
    /// `ContextActionService:SetImage` value.
    pub image: String,
    /// `ContextActionService:SetPosition` value.
    pub position: Vector2,
}

struct Binding {
    name: String,
    priority: i32,
    sequence: u64,
    inputs: Vec<ActionInput>,
    handler: Option<ActionHandler>,
    create_touch_button: bool,
    touch_button: Option<TouchButtonId>,
    /// A core UI binding: hidden from inspection and immune to unbinding.
    core: bool,
}

/// One in-progress discrete input and the actions that saw its `Begin`.
struct Claim {
    input: InputObject,
    participants: Vec<String>,
    owner: Option<String>,
    claimed: bool,
    order: u64,
}

/// Whether an input reports samples without a `Begin` phase and therefore
/// re-traverses the action stack on every change.
fn is_continuous(input: &InputObject) -> bool {
    matches!(
        input.user_input_type(),
        UserInputType::MouseMovement
            | UserInputType::MouseWheel
            | UserInputType::Accelerometer
            | UserInputType::Gyro
    ) || matches!(
        input.key_code(),
        KeyCode::Thumbstick1 | KeyCode::Thumbstick2
    )
}

/// The `ContextActionService` binding table.
pub struct ContextActionService {
    bindings: Vec<Binding>,
    claims: Vec<Claim>,
    touch_buttons: Vec<TouchButtonInfo>,
    next_sequence: u64,
    next_claim_order: u64,
    next_touch_button: u64,
}

impl std::fmt::Debug for ContextActionService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ContextActionService")
            .field("bindings", &self.bindings.len())
            .field("claims", &self.claims.len())
            .field("touch_buttons", &self.touch_buttons.len())
            .finish()
    }
}

impl Default for ContextActionService {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextActionService {
    /// Creates an empty service.
    pub fn new() -> Self {
        Self {
            bindings: Vec::new(),
            claims: Vec::new(),
            touch_buttons: Vec::new(),
            next_sequence: 0,
            next_claim_order: 0,
            next_touch_button: 0,
        }
    }

    /// Binds an action at the default priority [`ContextActionPriority::Medium`].
    pub fn bind_action(
        &mut self,
        action_name: &str,
        handler: ActionHandler,
        create_touch_button: bool,
        inputs: impl IntoIterator<Item = ActionInput>,
    ) {
        self.bind_action_at_priority(
            action_name,
            handler,
            create_touch_button,
            ContextActionPriority::Medium.value(),
            inputs,
        );
    }

    /// Binds an action at an explicit priority. Higher priorities run first;
    /// equal priorities run newest first.
    pub fn bind_action_at_priority(
        &mut self,
        action_name: &str,
        handler: ActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: impl IntoIterator<Item = ActionInput>,
    ) {
        self.remove_binding(action_name, false);
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        let touch_button = if create_touch_button && self.touch_buttons.len() < 7 {
            let id = TouchButtonId(self.next_touch_button);
            self.next_touch_button += 1;
            self.touch_buttons.push(TouchButtonInfo {
                id,
                action_name: action_name.to_owned(),
                title: String::new(),
                description: String::new(),
                image: String::new(),
                position: Vector2::ZERO,
            });
            Some(id)
        } else {
            None
        };
        let index = self.bindings.len();
        self.bindings.push(Binding {
            name: action_name.to_owned(),
            priority,
            sequence,
            inputs: inputs.into_iter().collect(),
            handler: Some(handler),
            create_touch_button,
            touch_button,
            core: false,
        });
        self.apply_steal(index);
    }

    /// Binds a protected core UI action.
    ///
    /// Core bindings participate in the ordinary priority traversal, so a
    /// higher-priority binding runs first. They are hidden from
    /// `GetBoundActionInfo`/`GetAllBoundActionInfo`, are not listed in the
    /// action stack seen by place scripts, and survive
    /// `UnbindAction`/`UnbindAllActions`. The core UI uses this for Escape, Tab
    /// and the chat openers.
    pub fn bind_core_action(
        &mut self,
        action_name: &str,
        handler: ActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: impl IntoIterator<Item = ActionInput>,
    ) {
        self.remove_binding(action_name, true);
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        let touch_button = if create_touch_button && self.touch_buttons.len() < 7 {
            let id = TouchButtonId(self.next_touch_button);
            self.next_touch_button += 1;
            self.touch_buttons.push(TouchButtonInfo {
                id,
                action_name: action_name.to_owned(),
                title: String::new(),
                description: String::new(),
                image: String::new(),
                position: Vector2::ZERO,
            });
            Some(id)
        } else {
            None
        };
        let index = self.bindings.len();
        self.bindings.push(Binding {
            name: action_name.to_owned(),
            priority,
            sequence,
            inputs: inputs.into_iter().collect(),
            handler: Some(handler),
            create_touch_button,
            touch_button,
            core: true,
        });
        self.apply_steal(index);
    }

    /// Removes a non-core binding and its touch button. Unbinding an unused or
    /// core name is a no-op.
    pub fn unbind_action(&mut self, action_name: &str) {
        self.remove_binding(action_name, false);
    }

    /// Removes one core UI binding and its touch button.
    ///
    /// Only `ContextActionService:UnbindCoreAction` reaches this method; a
    /// place script's `UnbindAction` must not remove a protected core binding.
    pub fn unbind_core_action(&mut self, action_name: &str) {
        self.remove_binding(action_name, true);
    }

    /// Cancels every owned in-progress input in creation order, then removes
    /// every non-core binding and touch button. Core UI bindings survive.
    pub fn unbind_all_actions(&mut self) {
        let mut order: Vec<usize> = (0..self.claims.len()).collect();
        order.sort_by_key(|&index| self.claims[index].order);
        for index in order {
            let core_owner = self.claims[index].owner.as_deref().is_some_and(|owner| {
                self.bindings
                    .iter()
                    .any(|binding| binding.core && binding.name == owner)
            });
            if !core_owner {
                self.cancel_owner(index);
            }
        }
        let names: Vec<String> = self
            .bindings
            .iter()
            .filter(|binding| !binding.core)
            .map(|binding| binding.name.clone())
            .collect();
        for name in names {
            self.remove_binding(&name, false);
        }
        self.claims
            .retain(|claim| claim.owner.is_some() || !claim.participants.is_empty());
    }

    /// Returns the binding named `action_name`.
    pub fn get_bound_action_info(&self, action_name: &str) -> Option<BoundActionInfo<'_>> {
        self.bindings
            .iter()
            .find(|binding| !binding.core && binding.name == action_name)
            .map(|binding| BoundActionInfo {
                name: &binding.name,
                priority: binding.priority,
                inputs: &binding.inputs,
                create_touch_button: binding.create_touch_button,
                touch_button: binding.touch_button,
            })
    }

    /// Returns every binding in stack order, highest priority and newest
    /// first.
    pub fn get_all_bound_action_info(&self) -> Vec<BoundActionInfo<'_>> {
        let mut order: Vec<usize> = (0..self.bindings.len())
            .filter(|&index| !self.bindings[index].core)
            .collect();
        order.sort_by_key(|&index| self.sort_key(index));
        order
            .into_iter()
            .map(|index| {
                let binding = &self.bindings[index];
                BoundActionInfo {
                    name: &binding.name,
                    priority: binding.priority,
                    inputs: &binding.inputs,
                    create_touch_button: binding.create_touch_button,
                    touch_button: binding.touch_button,
                }
            })
            .collect()
    }

    /// Returns the touch button created for an action, if one exists.
    pub fn get_button(&self, action_name: &str) -> Option<TouchButtonId> {
        self.bindings
            .iter()
            .find(|binding| !binding.core && binding.name == action_name)
            .and_then(|binding| binding.touch_button)
    }

    /// Returns the presentation state of a touch button.
    pub fn get_button_info(&self, id: TouchButtonId) -> Option<&TouchButtonInfo> {
        self.touch_buttons.iter().find(|button| button.id == id)
    }

    /// Sets the title of an action's touch button.
    pub fn set_title(&mut self, action_name: &str, title: &str) {
        self.with_button(action_name, |button| button.title = title.to_owned());
    }

    /// Sets the description of an action's touch button.
    pub fn set_description(&mut self, action_name: &str, description: &str) {
        self.with_button(action_name, |button| {
            button.description = description.to_owned();
        });
    }

    /// Sets the image of an action's touch button.
    pub fn set_image(&mut self, action_name: &str, image: &str) {
        self.with_button(action_name, |button| button.image = image.to_owned());
    }

    /// Sets the position of an action's touch button.
    pub fn set_position(&mut self, action_name: &str, position: Vector2) {
        self.with_button(action_name, |button| button.position = position);
    }

    fn with_button(&mut self, action_name: &str, change: impl FnOnce(&mut TouchButtonInfo)) {
        let Some(id) = self.get_button(action_name) else {
            return;
        };
        if let Some(button) = self.touch_buttons.iter_mut().find(|button| button.id == id) {
            change(button);
        }
    }

    fn sort_key(&self, index: usize) -> (std::cmp::Reverse<i32>, std::cmp::Reverse<u64>) {
        let binding = &self.bindings[index];
        (
            std::cmp::Reverse(binding.priority),
            std::cmp::Reverse(binding.sequence),
        )
    }

    fn matching_indices(&self, input: &InputObject) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.bindings.len())
            .filter(|&index| {
                let binding = &self.bindings[index];
                binding.inputs.iter().any(|entry| entry.matches(input))
            })
            .collect();
        indices.sort_by_key(|&index| self.sort_key(index));
        indices
    }

    fn call(
        &mut self,
        index: usize,
        state: UserInputState,
        input: &InputObject,
    ) -> ContextActionResult {
        let name = self.bindings[index].name.clone();
        let mut handler = self.bindings[index].handler.take();
        let result = match handler.as_mut() {
            Some(handler) => handler(&ActionCall {
                action_name: &name,
                input_state: state,
                input_object: input,
            }),
            None => ContextActionResult::Sink,
        };
        self.bindings[index].handler = handler;
        result
    }

    pub(crate) fn dispatch(&mut self, input: &InputObject) -> bool {
        let state = input.user_input_state();
        let claim_index = self
            .claims
            .iter()
            .position(|claim| claim.input.ptr_eq(input));
        if state == UserInputState::Begin {
            return self.dispatch_begin(input);
        }
        if let Some(index) = claim_index {
            let empty = self.claims[index].participants.is_empty();
            let processed = if empty {
                let sunk = self.dispatch_fresh(input);
                let claimed = self.claims[index].claimed || sunk;
                self.claims[index].claimed = claimed;
                claimed
            } else {
                self.dispatch_participants(index, input)
            };
            if matches!(state, UserInputState::End | UserInputState::Cancel) {
                self.claims.remove(index);
            }
            processed
        } else if is_continuous(input) {
            // Continuous inputs re-traverse the matching stack for every
            // sample; they have no participant list or pairing.
            self.dispatch_fresh(input)
        } else {
            // A discrete phase without a claim means the input never saw a
            // `Begin` here; do not deliver an unmatched `End`/`Change`.
            false
        }
    }

    fn dispatch_begin(&mut self, input: &InputObject) -> bool {
        let indices = self.matching_indices(input);
        if indices.is_empty() {
            return false;
        }
        let mut participants = Vec::with_capacity(indices.len());
        let mut owner = None;
        for index in indices {
            let name = self.bindings[index].name.clone();
            let result = self.call(index, input.user_input_state(), input);
            participants.push(name.clone());
            if result != ContextActionResult::Pass {
                owner = Some(name);
                break;
            }
        }
        let claimed = owner.is_some();
        let order = self.next_claim_order;
        self.next_claim_order += 1;
        self.claims.push(Claim {
            input: input.clone(),
            participants,
            owner,
            claimed,
            order,
        });
        claimed
    }

    /// Runs the full matching stack for a continuous sample or for a phase
    /// after the participant list was cleared by a steal.
    fn dispatch_fresh(&mut self, input: &InputObject) -> bool {
        let indices = self.matching_indices(input);
        let mut sunk = false;
        for index in indices {
            if self.call(index, input.user_input_state(), input) != ContextActionResult::Pass {
                sunk = true;
                break;
            }
        }
        sunk
    }

    fn dispatch_participants(&mut self, claim_index: usize, input: &InputObject) -> bool {
        let participants = self.claims[claim_index].participants.clone();
        for name in participants {
            if let Some(index) = self
                .bindings
                .iter()
                .position(|binding| binding.name == name)
                && self.call(index, input.user_input_state(), input) != ContextActionResult::Pass
            {
                self.claims[claim_index].claimed = true;
                self.claims[claim_index].owner = Some(name);
            }
        }
        self.claims[claim_index].claimed
    }

    /// Drops an input's claim without a cancellation callback, for a phase
    /// that another layer consumed.
    pub(crate) fn abandon(&mut self, input: &InputObject) {
        self.claims.retain(|claim| !claim.input.ptr_eq(input));
    }

    /// Cancels the owner of an in-progress input and forgets it, for a
    /// forced cancellation such as a window focus loss.
    pub(crate) fn cancel_input(&mut self, input: &InputObject) {
        if let Some(index) = self
            .claims
            .iter()
            .position(|claim| claim.input.ptr_eq(input))
        {
            self.cancel_owner(index);
            self.claims.remove(index);
        }
    }

    fn cancel_owner(&mut self, claim_index: usize) {
        let Some(owner) = self.claims[claim_index].owner.clone() else {
            return;
        };
        if let Some(index) = self
            .bindings
            .iter()
            .position(|binding| binding.name == owner)
        {
            let synthetic = InputObject::cancellation();
            self.call(index, UserInputState::Cancel, &synthetic);
        }
        self.claims[claim_index].owner = None;
        self.claims[claim_index].participants.clear();
    }

    fn remove_binding(&mut self, action_name: &str, core: bool) {
        let Some(position) = self
            .bindings
            .iter()
            .position(|binding| binding.name == action_name && binding.core == core)
        else {
            return;
        };
        let mut index = 0;
        while index < self.claims.len() {
            let owned = self.claims[index]
                .owner
                .as_deref()
                .is_some_and(|owner| owner == action_name);
            if owned {
                self.cancel_owner(index);
            }
            self.claims[index]
                .participants
                .retain(|participant| participant != action_name);
            index += 1;
        }
        if let Some(button) = self.bindings[position].touch_button {
            self.touch_buttons.retain(|entry| entry.id != button);
        }
        self.bindings.remove(position);
    }

    /// Cancels an owner that a new higher binding stole from.
    fn apply_steal(&mut self, new_index: usize) {
        let new_priority = self.bindings[new_index].priority;
        let new_sequence = self.bindings[new_index].sequence;
        let mut index = 0;
        while index < self.claims.len() {
            let input = self.claims[index].input.clone();
            let matches = self.bindings[new_index]
                .inputs
                .iter()
                .any(|entry| entry.matches(&input));
            if !matches {
                index += 1;
                continue;
            }
            let owner = self.claims[index].owner.clone();
            let Some(owner_name) = owner else {
                index += 1;
                continue;
            };
            let owner_binding = self
                .bindings
                .iter()
                .position(|binding| binding.name == owner_name);
            let above = match owner_binding {
                Some(owner_index) => {
                    let owner_priority = self.bindings[owner_index].priority;
                    let owner_sequence = self.bindings[owner_index].sequence;
                    new_priority > owner_priority
                        || (new_priority == owner_priority && new_sequence > owner_sequence)
                }
                None => true,
            };
            if above {
                self.cancel_owner(index);
            }
            index += 1;
        }
    }
}
