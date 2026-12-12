//! The client engine's input wiring.
//!
//! [`InputRuntime`] owns the `rbx-input` service and the DOM-to-GUI hit tester
//! the service queries for sink decisions. The front end queues normalized
//! [`HostEvent`] values with [`super::Engine::push_input`]; the client frame
//! dispatches them as one batch at the input row of
//! `docs/spec/frame-pipeline.md`, and the ordered signals are delivered to the
//! script host through the provider trait in `rbx-script`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use rbx_dom::{Dom, Instance};
use rbx_gui::{NodeId, Viewport};
use rbx_input::{
    ActionCall, ActionHandler, ActionInput, ContextActionResult, DeviceCapabilities, GuiHitTest,
    GuiTarget, HostEvent, InputEvent, InputObject, InputObjectProperty, InputSink, KeyCode,
    MouseBehavior, PreferredInput, UserInputService, UserInputState, UserInputType,
};
use rbx_math::{Vector2, Vector3};
use rbx_script::{
    ActionCallView, ActionInputView, BoundActionInfoView, GuiInteraction, GuiSignalSink,
    InputActionHandler, InputEventSink, InputEventView, InputObjectView, InputProperty,
    InputProvider, InputProviderError, LayoutNodeTree, PageChange, PageLayoutState, PageRequest,
    ScriptMetadata,
};
use rbx_variant::{EnumValue, Ref, Variant};

use super::gui::{DeliveredGuiAction, GuiScene, MonospaceFontMetrics, PlayerGuiHitTest};
use super::scene::bool_property;

/// The default client area used before a front end supplies one.
const DEFAULT_CLIENT_SIZE: Vector2 = Vector2::new(1920.0, 1080.0);

/// State shared between the input runtime and the synchronous GUI observer.
///
/// The observer runs inside `UserInputService::dispatch_batch` and cannot
/// borrow the runtime, so everything it reads lives behind this handle.
pub(crate) struct InputShared {
    dom: Rc<Dom>,
    objects: Rc<RefCell<HashMap<InputObject, Weak<ScriptInputObject>>>>,
    mirror: RefCell<Mirror>,
    client_size: Cell<Vector2>,
    metadata: Rc<dyn ScriptMetadata>,
    /// The ordered GUI-layer actions the last batches delivered.
    gui_deliveries: Rc<RefCell<Vec<DeliveredGuiAction>>>,
    /// The input targets resolved from the most recent GUI layout.
    gui_targets: RefCell<HashMap<u64, GuiTarget>>,
    /// Focus deliveries already reported by a synchronous method call.
    suppressed_focus: RefCell<Vec<u64>>,
    /// Release deliveries already reported by a synchronous method call.
    suppressed_release: RefCell<Vec<u64>>,
    /// The sink installed for the dispatch in progress, when any.
    gui_sink: RefCell<Option<Rc<dyn GuiSignalSink>>>,
    /// The gamepad-navigation selection, mirrored from `GuiService`.
    selected: RefCell<Option<GuiTarget>>,
}

impl InputShared {
    /// The tree the GUI scene is mapped from.
    pub(crate) fn dom(&self) -> &Dom {
        &self.dom
    }

    /// The live script view for one input object.
    pub(crate) fn input_view(&self, input: &InputObject) -> Rc<dyn InputObjectView> {
        object_rc(&self.objects, input)
    }

    /// A reflection default for a class property.
    pub(crate) fn default_property(&self, class: &str, name: &str) -> Option<Variant> {
        self.metadata.default_property(class, name)
    }

    /// Whether a keyboard key is held, read through the query mirror.
    pub(crate) fn is_key_down(&self, key_code: u32) -> bool {
        KeyCode::from_value(key_code).is_some_and(|code| {
            self.mirror
                .borrow()
                .keys
                .iter()
                .any(|input| input.object.key_code() == code)
        })
    }

    /// The client-area size in pixels.
    pub(crate) fn client_size(&self) -> Vector2 {
        self.client_size.get()
    }

    /// Whether a synchronous focus call already reported this delivery.
    pub(crate) fn consume_focus_suppression(&self, target: rbx_input::GuiTargetId) -> bool {
        remove_suppression(&self.suppressed_focus, target.get())
    }

    /// Whether a synchronous release call already reported this delivery.
    pub(crate) fn consume_release_suppression(&self, target: rbx_input::GuiTargetId) -> bool {
        remove_suppression(&self.suppressed_release, target.get())
    }

    /// Resolves the input target for an instance referent.
    pub(crate) fn resolve_target(&self, referent: rbx_variant::Ref) -> Option<GuiTarget> {
        if let Some(target) = self.gui_targets.borrow().get(&referent.get()) {
            return Some(target.clone());
        }
        let scene = GuiScene::from_dom(&self.dom);
        let target = scene.targets().get(&NodeId(referent.get())).cloned()?;
        self.gui_targets
            .borrow_mut()
            .insert(referent.get(), target.clone());
        Some(target)
    }

    /// The sink for the dispatch in progress.
    pub(crate) fn gui_sink(&self) -> Option<Rc<dyn GuiSignalSink>> {
        self.gui_sink.borrow().clone()
    }

    /// The current gamepad-navigation selection.
    pub(crate) fn selected(&self) -> Option<GuiTarget> {
        self.selected.borrow().clone()
    }

    /// Replaces the gamepad-navigation selection.
    pub(crate) fn set_selected(&self, target: Option<GuiTarget>) {
        *self.selected.borrow_mut() = target;
    }
}

/// The editing state of the focused `TextBox` a window host presents.
///
/// Positions are logical screen pixels, the same space GUI layout uses. The
/// window uses them for the IME candidate anchor and clipboard selection; it
/// never writes the tree directly.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusedTextBoxState {
    /// `TextBox.Text`.
    pub text: String,
    /// `TextBox.CursorPosition`, one-based; `-1` when it was never set.
    pub cursor_position: i32,
    /// `TextBox.SelectionStart`, one-based; `-1` for no selection.
    pub selection_start: i32,
    /// `AbsolutePosition` in logical screen pixels.
    pub absolute_position: Vector2,
    /// `AbsoluteSize` in logical screen pixels.
    pub absolute_size: Vector2,
    /// `TextBox.MultiLine`.
    pub multiline: bool,
}

impl FocusedTextBoxState {
    /// The selected text, if the box has a non-empty selection.
    ///
    /// Both properties are one-based character offsets; values outside the
    /// text or inside a UTF-8 sequence are clamped to the nearest boundary.
    pub fn selection_text(&self) -> Option<String> {
        let text = &self.text;
        let len = text.len();
        let cursor = if self.cursor_position <= 0 {
            len
        } else {
            (self.cursor_position as usize - 1).min(len)
        };
        if self.selection_start <= 0 {
            return None;
        }
        let start = (self.selection_start as usize - 1).min(len);
        if start == cursor {
            return None;
        }
        let (mut start, mut end) = (start.min(cursor), start.max(cursor));
        while start > 0 && !text.is_char_boundary(start) {
            start -= 1;
        }
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if start == end {
            return None;
        }
        Some(text[start..end].to_owned())
    }
}

/// The window-visible input and cursor state of one client.
///
/// It is a plain snapshot so a window backend can apply cursor, lock, IME and
/// clipboard policy after a frame without borrowing the input service.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowInputState {
    /// The client window is focused.
    pub window_focused: bool,
    /// The configured `MouseBehavior`.
    pub mouse_behavior: MouseBehavior,
    /// The lock is in force (focused, not overridden by a modal button).
    pub mouse_locked: bool,
    /// The full-window reported pointer position in logical pixels.
    pub mouse_position: Vector2,
    /// `MouseIconEnabled`.
    pub mouse_icon_enabled: bool,
    /// `UserInputService.MouseIcon`, empty when unset.
    pub mouse_icon: String,
    /// `Player:GetMouse().Icon`, empty when unset.
    pub player_mouse_icon: String,
    /// `OverrideMouseIconBehavior`: 0 `None`, 1 `ForceShow`, 2 `ForceHide`.
    pub mouse_icon_override: u32,
    /// Core UI (top bar, menu, chat) owns the keyboard.
    pub core_ui_keyboard_focus: bool,
    /// The focused player `TextBox`, when one exists.
    pub text_box: Option<FocusedTextBoxState>,
    /// The top-left GUI inset in logical pixels.
    pub gui_inset: Vector2,
}

/// The client input pipeline over the engine's DOM.
pub(crate) struct InputRuntime {
    shared: Rc<InputShared>,
    service: RefCell<UserInputService>,
    /// The ordered events the last dispatch handed to scripts, kept for the
    /// native player controller until it takes them.
    last_events: RefCell<Vec<InputEvent>>,
    pending: RefCell<Vec<HostEvent>>,
    pending_mutations: RefCell<Vec<ServiceMutation>>,
    gui_inset: Cell<Vector2>,
    /// True once the host installed its own GUI hit tester. The built-in
    /// monospace rebuild must then leave it alone on every input batch.
    gui_override: Cell<bool>,
    mouse_icon_enabled: Cell<bool>,
    /// `Player:GetMouse().Icon`, the script-owned cursor content reference.
    player_mouse_icon: RefCell<String>,
    touch_screen: Cell<bool>,
    /// The observer installed on the service for synchronous GUI signals.
    observer: Rc<RefCell<super::gui_events::GuiDispatchObserver>>,
    /// A script-requested text-box focus that may not be in the laid-out GUI
    /// scene yet. The native service catches up once the box resolves.
    direct_focus: RefCell<Option<rbx_variant::Ref>>,
}

/// The queryable state last read from the service.
///
/// Scripts running inside a `ContextActionService` callback execute while the
/// service is mutably borrowed; their queries read this snapshot instead of
/// re-entering the service. Signals are delivered after the batch, when the
/// snapshot is current.
#[derive(Debug)]
struct Mirror {
    keys: Vec<Rc<ScriptInputObject>>,
    mouse_buttons: Vec<Rc<ScriptInputObject>>,
    mouse_location: Vector2,
    mouse_delta: Vector2,
    last_input_type: UserInputType,
    preferred_input: PreferredInput,
    connected_gamepads: Vec<UserInputType>,
    gamepad_state: Vec<(UserInputType, Vec<Rc<ScriptInputObject>>)>,
    gamepad_held: Vec<(UserInputType, Vec<u32>)>,
    focused_text_box: Option<u64>,
    navigation_gamepads: Vec<UserInputType>,
    bound_actions: Vec<BoundActionInfoView>,
    mouse_behavior: MouseBehavior,
    mouse_delta_sensitivity: f32,
    mouse_enabled: bool,
    keyboard_enabled: bool,
    touch_enabled: bool,
    gamepad_enabled: bool,
}

impl Mirror {
    fn empty() -> Self {
        Self {
            keys: Vec::new(),
            mouse_buttons: Vec::new(),
            mouse_location: Vector2::ZERO,
            mouse_delta: Vector2::ZERO,
            last_input_type: UserInputType::None,
            preferred_input: PreferredInput::KeyboardAndMouse,
            connected_gamepads: Vec::new(),
            gamepad_state: Vec::new(),
            gamepad_held: Vec::new(),
            focused_text_box: None,
            navigation_gamepads: Vec::new(),
            bound_actions: Vec::new(),
            mouse_behavior: MouseBehavior::Default,
            mouse_delta_sensitivity: 1.0,
            mouse_enabled: true,
            keyboard_enabled: true,
            touch_enabled: false,
            gamepad_enabled: false,
        }
    }
}

/// One service mutation that arrived while a dispatch owned the service.
#[derive(Debug, Clone)]
enum ServiceMutation {
    MouseBehavior(MouseBehavior),
    MouseDeltaSensitivity(f32),
    MouseEnabled(bool),
    KeyboardEnabled(bool),
    TouchEnabled(bool),
    GamepadsEnabled(bool),
    NavigationGamepad(UserInputType, bool),
    CaptureFocus(rbx_variant::Ref),
    ReleaseFocus(bool),
    Select(Option<GuiTarget>),
}

impl InputRuntime {
    /// Builds a runtime over a DOM with a desktop device profile.
    ///
    /// The host upgrades the profile when its window delivers a touch contact
    /// or when it boots a touch-capable session.
    pub(crate) fn new(dom: Rc<Dom>, metadata: Rc<dyn ScriptMetadata>) -> Self {
        let service = UserInputService::new(DeviceCapabilities::default());
        let shared = Rc::new(InputShared {
            dom,
            objects: Rc::new(RefCell::new(HashMap::new())),
            mirror: RefCell::new(Mirror::empty()),
            client_size: Cell::new(DEFAULT_CLIENT_SIZE),
            metadata,
            gui_deliveries: Rc::new(RefCell::new(Vec::new())),
            gui_targets: RefCell::new(HashMap::new()),
            suppressed_focus: RefCell::new(Vec::new()),
            suppressed_release: RefCell::new(Vec::new()),
            gui_sink: RefCell::new(None),
            selected: RefCell::new(None),
        });
        let observer = Rc::new(RefCell::new(super::gui_events::GuiDispatchObserver::new(
            Rc::clone(&shared),
        )));
        let mut service = service;
        service.set_gui_observer(Some(observer.clone()));
        let runtime = Self {
            shared,
            service: RefCell::new(service),
            last_events: RefCell::new(Vec::new()),
            pending: RefCell::new(Vec::new()),
            pending_mutations: RefCell::new(Vec::new()),
            gui_inset: Cell::new(Vector2::ZERO),
            gui_override: Cell::new(false),
            mouse_icon_enabled: Cell::new(true),
            player_mouse_icon: RefCell::new(String::new()),
            touch_screen: Cell::new(false),
            observer,
            direct_focus: RefCell::new(None),
        };
        runtime.refresh();
        runtime
    }

    /// Queues normalized host events for the next client frame.
    pub(crate) fn push(&self, events: impl IntoIterator<Item = HostEvent>) {
        self.pending.borrow_mut().extend(events);
    }

    /// Sets the client-area size used for layout and `LockCenter`.
    pub(crate) fn set_client_size(&self, size: Vector2) {
        self.shared.client_size.set(size);
        self.service.borrow_mut().set_client_size(size);
    }

    /// Sets the top-left GUI inset.
    pub(crate) fn set_gui_inset(&self, inset: Vector2) {
        self.gui_inset.set(inset);
        self.service.borrow_mut().set_gui_inset(inset);
    }

    /// Whether the platform has been marked as touch-capable.
    pub(crate) fn touchscreen_capability(&self) -> bool {
        self.touch_screen.get()
    }

    /// Marks the platform as touch-capable.
    ///
    /// The windowed host calls this when a `WindowEvent::Touch` arrives (a
    /// device may report touch support only after the first contact) and the
    /// headless `--touch` profile calls it before the first script step.
    /// `TouchScreenEnabled` and, unless a script disabled it, `TouchEnabled`
    /// switch on and queue their property-changed signals.
    pub(crate) fn set_touchscreen_capability(&self, touch: bool) {
        if !touch || self.touch_screen.get() {
            return;
        }
        self.touch_screen.set(true);
        self.service.borrow_mut().enable_touch_screen();
        self.refresh();
    }

    /// Installs a host-built GUI hit tester.
    ///
    /// The first installation also disables the built-in monospace rebuild, so
    /// a host that lays the GUI out with real font metrics keeps its tester
    /// across every input batch.
    pub(crate) fn set_gui_test(&self, test: Box<dyn GuiHitTest>) {
        self.service.borrow_mut().set_gui(test);
        self.gui_override.set(true);
    }

    /// The client area size in pixels.
    pub(crate) fn client_size(&self) -> Vector2 {
        self.shared.client_size.get()
    }

    /// The top-left GUI inset in pixels.
    pub(crate) fn gui_inset(&self) -> Vector2 {
        self.gui_inset.get()
    }

    /// Whether a host installed its own GUI layout and hit tester.
    pub(crate) fn has_gui_override(&self) -> bool {
        self.gui_override.get()
    }

    /// Runs a query against the live `UserInputService` state.
    ///
    /// The native controller reads held keys, buttons, sticks and pointer
    /// position through this accessor; it never holds the borrow.
    pub(crate) fn with_service<R>(&self, query: impl FnOnce(&UserInputService) -> R) -> R {
        query(&self.service.borrow())
    }

    /// Takes the ordered events of the last dispatched batch.
    ///
    /// The script-facing input row drains the service once per frame; the
    /// native controller consumes the same batch afterwards so it can honour
    /// `gameProcessedEvent`.
    pub(crate) fn take_input_events(&self) -> Vec<InputEvent> {
        std::mem::take(&mut *self.last_events.borrow_mut())
    }

    /// Dispatches pending input for a host without a client input row.
    ///
    /// An offline player driven by an embedding host still needs the input
    /// snapshot; a client frame reaches the same state through its regular
    /// input row.
    pub(crate) fn dispatch_controls(&self, time_ms: f32) {
        self.begin_frame();
        let _ = self.dispatch_frame(time_ms);
        let events = self.service.borrow_mut().drain_events();
        *self.last_events.borrow_mut() = events;
    }

    /// Rebuilds the GUI hit tester from the current DOM and layout.
    ///
    /// A host that installed its own tester keeps it: the windowed client
    /// builds the layout once per frame with system font metrics and must not
    /// have it replaced by the deterministic monospace fallback mid-frame.
    fn install_gui(&self) {
        if self.gui_override.get() {
            return;
        }
        let scene = GuiScene::from_dom(&self.shared.dom);
        // `rbx-input` hands the hit tester GUI-space points; the tester adds
        // the top-left inset back, so the layout uses the same inset.
        let inset = self.gui_inset.get();
        let viewport = Viewport::desktop(self.shared.client_size.get(), inset);
        let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
        // The scene mapper reads stored enum values only. A `GuiButton` that
        // never assigned `InputSink` therefore maps as `None`, while the
        // reflection default is `Activate`; apply the class default here so a
        // plain button still sinks its primary press.
        let mut targets: HashMap<_, GuiTarget> = scene.targets().clone();
        for (id, target) in &mut targets {
            let Some(instance) = scene.instance(*id) else {
                continue;
            };
            if target.input_sink != InputSink::None || instance.get_property("InputSink").is_some()
            {
                continue;
            }
            if let Some(Variant::Enum(EnumValue(value))) = self
                .shared
                .metadata
                .default_property(instance.class_name(), "InputSink")
            {
                target.input_sink = input_sink_from_value(value);
            }
        }
        self.shared.gui_targets.borrow_mut().clear();
        for (node, target) in &targets {
            self.shared
                .gui_targets
                .borrow_mut()
                .insert(node.0, target.clone());
        }
        self.service
            .borrow_mut()
            .set_gui(Box::new(PlayerGuiHitTest::with_shared_deliveries(
                layout,
                targets,
                Rc::clone(&self.shared.gui_deliveries),
                inset,
            )));
    }

    /// Mirrors `GuiService` navigation settings and the current selection
    /// into the input service before a batch.
    fn sync_gui_service(&self) {
        let root = self.shared.dom.root();
        let gui_service = root.get_service("GuiService").ok().flatten();
        let navigation = gui_service
            .as_ref()
            .and_then(|service| bool_property(service, "GuiNavigationEnabled"))
            .unwrap_or(false);
        let auto_select = gui_service
            .as_ref()
            .and_then(|service| bool_property(service, "AutoSelectGuiEnabled"))
            .unwrap_or(false);
        let selected = self.shared.selected();
        let mut service = self.service.borrow_mut();
        service.set_gui_navigation_enabled(navigation);
        service.set_auto_select_gui_enabled(auto_select);
        service.set_selected_object(selected);
    }

    /// The referent of the gamepad-selected object, when one is selected.
    pub(crate) fn selected_object(&self) -> Option<Ref> {
        self.shared
            .selected()
            .and_then(|target| Ref::new(target.id.get()))
    }

    /// The state shared with the synchronous GUI observer.
    pub(crate) fn shared(&self) -> &Rc<InputShared> {
        &self.shared
    }

    /// The shared GUI delivery buffer recorded by the hit tester.
    pub(crate) fn gui_deliveries(&self) -> Rc<RefCell<Vec<super::gui::DeliveredGuiAction>>> {
        Rc::clone(&self.shared.gui_deliveries)
    }

    /// Takes the GUI-layer actions recorded since the previous call.
    pub(crate) fn take_gui_deliveries(&self) -> Vec<super::gui::DeliveredGuiAction> {
        std::mem::take(&mut *self.shared.gui_deliveries.borrow_mut())
    }

    /// Replaces the target map used for script-driven focus requests.
    pub(crate) fn set_gui_targets(&self, targets: HashMap<rbx_gui::NodeId, GuiTarget>) {
        let mut map = self.shared.gui_targets.borrow_mut();
        map.clear();
        for (node, target) in targets {
            map.insert(node.0, target);
        }
    }

    /// Resolves the input target for an instance referent.
    fn resolve_target(&self, referent: rbx_variant::Ref) -> Option<GuiTarget> {
        self.shared.resolve_target(referent)
    }

    /// Reads the current service state into the mirror.
    fn refresh(&self) {
        let direct = *self.direct_focus.borrow();
        if let Some(referent) = direct {
            let focused = self
                .service
                .borrow()
                .get_focused_text_box()
                .map(rbx_input::GuiTargetId::get);
            if focused != Some(referent.get())
                && let Some(target) = self.shared.resolve_target(referent)
            {
                self.service.borrow_mut().capture_text_box_focus(target);
            }
        }
        let service = self.service.borrow();
        let mut mirror = self.shared.mirror.borrow_mut();
        mirror.keys = service
            .get_keys_pressed()
            .iter()
            .map(|input| self.object(input))
            .collect();
        mirror.mouse_buttons = service
            .get_mouse_buttons_pressed()
            .iter()
            .map(|input| self.object(input))
            .collect();
        mirror.mouse_location = service.get_mouse_location();
        mirror.mouse_delta = service.get_mouse_delta();
        mirror.last_input_type = service.get_last_input_type();
        mirror.preferred_input = service.preferred_input();
        mirror.connected_gamepads = service.get_connected_gamepads();
        mirror.gamepad_state = mirror
            .connected_gamepads
            .iter()
            .map(|pad| {
                let state = service
                    .get_gamepad_state(*pad)
                    .iter()
                    .map(|input| self.object(input))
                    .collect();
                (*pad, state)
            })
            .collect();
        mirror.gamepad_held = mirror
            .gamepad_state
            .iter()
            .map(|(pad, state)| {
                let held = state
                    .iter()
                    .filter(|input| service.is_gamepad_button_down(*pad, input.object.key_code()))
                    .map(|input| input.object.key_code() as u32)
                    .collect();
                (*pad, held)
            })
            .collect();
        mirror.focused_text_box = service
            .get_focused_text_box()
            .map(rbx_input::GuiTargetId::get)
            .or_else(|| direct.map(|referent| referent.get()));
        mirror.navigation_gamepads = service.get_navigation_gamepads();
        mirror.bound_actions = service
            .context_action_ref()
            .get_all_bound_action_info()
            .iter()
            .map(|info| BoundActionInfoView {
                name: info.name.to_owned(),
                priority: info.priority,
                inputs: info.inputs.iter().map(map_action_input).collect(),
                create_touch_button: info.create_touch_button,
            })
            .collect();
        mirror.mouse_behavior = service.mouse_behavior();
        mirror.mouse_delta_sensitivity = service.mouse_delta_sensitivity();
        mirror.mouse_enabled = service.mouse_enabled();
        mirror.keyboard_enabled = service.keyboard_enabled();
        mirror.touch_enabled = service.touch_enabled();
        mirror.gamepad_enabled = service.gamepad_enabled();
    }

    /// The shared view for one live input object.
    fn object(&self, input: &InputObject) -> Rc<ScriptInputObject> {
        object_rc(&self.shared.objects, input)
    }

    /// Applies mutations that were queued while a dispatch owned the service.
    fn apply_pending_mutations(&self) {
        if self.service.try_borrow_mut().is_err() {
            return;
        }
        let mutations = std::mem::take(&mut *self.pending_mutations.borrow_mut());
        if mutations.is_empty() {
            return;
        }
        {
            let mut service = self.service.borrow_mut();
            for mutation in mutations {
                match mutation {
                    ServiceMutation::CaptureFocus(referent) => {
                        let Some(target) = self.resolve_target(referent) else {
                            continue;
                        };
                        let previous = service.get_focused_text_box();
                        let recorded = self.shared.gui_deliveries.borrow().len();
                        service.capture_text_box_focus(target.clone());
                        if service.get_focused_text_box() == Some(target.id)
                            && previous != Some(target.id)
                            && self.shared.gui_deliveries.borrow().len() > recorded
                        {
                            self.shared
                                .suppressed_focus
                                .borrow_mut()
                                .push(target.id.get());
                            if let Some(previous) = previous {
                                self.shared
                                    .suppressed_release
                                    .borrow_mut()
                                    .push(previous.get());
                            }
                        }
                    }
                    ServiceMutation::ReleaseFocus(submitted) => {
                        let previous = service.get_focused_text_box();
                        let recorded = self.shared.gui_deliveries.borrow().len();
                        service.release_text_box_focus(submitted);
                        if let Some(previous) = previous
                            && self.shared.gui_deliveries.borrow().len() > recorded
                        {
                            self.shared
                                .suppressed_release
                                .borrow_mut()
                                .push(previous.get());
                        }
                    }
                    other => apply_mutation(&mut service, other),
                }
            }
        }
        self.refresh();
    }

    /// Applies or queues a service mutation.
    fn mutate(&self, mutation: ServiceMutation) {
        match self.service.try_borrow_mut() {
            Ok(mut service) => {
                apply_mutation(&mut service, mutation);
                drop(service);
                self.refresh();
            }
            Err(_) => self.pending_mutations.borrow_mut().push(mutation),
        }
    }
}

impl InputRuntime {
    /// Maps and installs one binding, optionally as a protected core action.
    fn bind_mapped(
        &self,
        name: &str,
        handler: InputActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: Vec<ActionInputView>,
        core: bool,
    ) -> Result<(), InputProviderError> {
        let mut mapped = Vec::with_capacity(inputs.len());
        for input in inputs {
            match input {
                ActionInputView::Key(value) => {
                    let code =
                        KeyCode::from_value(value).ok_or(InputProviderError::InvalidValue {
                            kind: "KeyCode",
                            value,
                        })?;
                    mapped.push(ActionInput::Key(code));
                }
                ActionInputView::UserInput(value) => {
                    let input_type = user_input_type_from_value(value).ok_or(
                        InputProviderError::InvalidValue {
                            kind: "UserInputType",
                            value,
                        },
                    )?;
                    mapped.push(ActionInput::UserInput(input_type));
                }
                ActionInputView::PlayerAction(value) => {
                    mapped.extend(
                        player_action_keys(value)
                            .iter()
                            .copied()
                            .map(ActionInput::Key),
                    );
                }
            }
        }
        let objects = Rc::clone(&self.shared.objects);
        let mut handler = handler;
        let action_handler: ActionHandler = Box::new(move |call: &ActionCall<'_>| {
            let object = object_rc(&objects, call.input_object);
            let view = ActionCallView {
                action_name: call.action_name.to_owned(),
                input_state: call.input_state.value(),
                input_object: object,
            };
            if handler(&view) {
                ContextActionResult::Pass
            } else {
                ContextActionResult::Sink
            }
        });
        let mut service = self.service.borrow_mut();
        if core {
            service.context_action().bind_core_action(
                name,
                action_handler,
                create_touch_button,
                priority,
                mapped,
            );
        } else {
            service.context_action().bind_action_at_priority(
                name,
                action_handler,
                create_touch_button,
                priority,
                mapped,
            );
        }
        drop(service);
        self.refresh();
        Ok(())
    }
}

impl InputProvider for InputRuntime {
    fn begin_frame(&self) {
        self.service.borrow_mut().begin_frame();
    }

    fn dispatch_frame(&self, time_ms: f32) -> Result<bool, InputProviderError> {
        let sync = self.shared.gui_sink().is_some();
        self.observer.borrow_mut().begin_batch();
        let recorded = self.shared.gui_deliveries.borrow().len();
        self.apply_pending_mutations();
        let events = std::mem::take(&mut *self.pending.borrow_mut());
        if events
            .iter()
            .any(|event| matches!(event, HostEvent::Touch { .. }))
        {
            self.set_touchscreen_capability(true);
        }
        let result: Result<(), InputProviderError> = if events.is_empty() {
            Ok(())
        } else {
            self.sync_gui_service();
            self.install_gui();
            let result = {
                let mut service = self.service.borrow_mut();
                service.dispatch_batch(time_ms, &events)
            };
            self.apply_pending_mutations();
            self.refresh();
            result.map_err(|error| InputProviderError::HostEvent {
                detail: error.to_string(),
            })
        };
        if sync {
            // The observer already delivered these signals from inside the
            // dispatch; keep only deliveries from outside the batch for the
            // post-batch fallback path.
            self.shared.gui_deliveries.borrow_mut().drain(recorded..);
        }
        result.map(|_| !events.is_empty())
    }

    fn set_gui_signal_sink(&self, sink: Option<Rc<dyn GuiSignalSink>>) {
        *self.shared.gui_sink.borrow_mut() = sink;
    }

    fn drain_events(&self, sink: &mut dyn InputEventSink) -> Result<(), InputProviderError> {
        let events = self.service.borrow_mut().drain_events();
        *self.last_events.borrow_mut() = events.clone();
        for event in events {
            let view = self.convert_event(event);
            sink.deliver(view)?;
        }
        Ok(())
    }

    fn is_key_down(&self, key_code: u32) -> bool {
        KeyCode::from_value(key_code).is_some_and(|code| {
            self.shared
                .mirror
                .borrow()
                .keys
                .iter()
                .any(|input| input.object.key_code() == code)
        })
    }

    fn get_keys_pressed(&self) -> Vec<Rc<dyn InputObjectView>> {
        self.shared
            .mirror
            .borrow()
            .keys
            .iter()
            .map(|input| Rc::clone(input) as Rc<dyn InputObjectView>)
            .collect()
    }

    fn is_mouse_button_pressed(&self, input_type: u32) -> bool {
        let Some(button) = user_input_type_from_value(input_type) else {
            return false;
        };
        self.shared
            .mirror
            .borrow()
            .mouse_buttons
            .iter()
            .any(|input| input.object.user_input_type() == button)
    }

    fn get_mouse_buttons_pressed(&self) -> Vec<Rc<dyn InputObjectView>> {
        self.shared
            .mirror
            .borrow()
            .mouse_buttons
            .iter()
            .map(|input| Rc::clone(input) as Rc<dyn InputObjectView>)
            .collect()
    }

    fn get_mouse_location(&self) -> Vector2 {
        self.shared.mirror.borrow().mouse_location
    }

    fn get_mouse_delta(&self) -> Vector2 {
        self.shared.mirror.borrow().mouse_delta
    }

    fn get_last_input_type(&self) -> u32 {
        self.shared.mirror.borrow().last_input_type.value()
    }

    fn get_preferred_input(&self) -> u32 {
        self.shared.mirror.borrow().preferred_input as u32
    }

    fn is_gamepad_button_down(&self, pad: u32, key_code: u32) -> bool {
        let Some(pad) = user_input_type_from_value(pad) else {
            return false;
        };
        let Some(key) = KeyCode::from_value(key_code) else {
            return false;
        };
        self.shared
            .mirror
            .borrow()
            .gamepad_held
            .iter()
            .any(|(slot, held)| *slot == pad && held.contains(&(key as u32)))
    }

    fn get_gamepad_state(&self, pad: u32) -> Vec<Rc<dyn InputObjectView>> {
        let Some(pad) = user_input_type_from_value(pad) else {
            return Vec::new();
        };
        self.shared
            .mirror
            .borrow()
            .gamepad_state
            .iter()
            .find(|(slot, _)| *slot == pad)
            .map(|(_, state)| {
                state
                    .iter()
                    .map(|input| Rc::clone(input) as Rc<dyn InputObjectView>)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn get_connected_gamepads(&self) -> Vec<u32> {
        self.shared
            .mirror
            .borrow()
            .connected_gamepads
            .iter()
            .map(|pad| pad.value())
            .collect()
    }

    fn get_gamepad_connected(&self, pad: u32) -> bool {
        user_input_type_from_value(pad).is_some_and(|pad| {
            self.shared
                .mirror
                .borrow()
                .connected_gamepads
                .contains(&pad)
        })
    }

    fn gamepad_supports(&self, pad: u32, key_code: u32) -> bool {
        let Some(pad) = user_input_type_from_value(pad) else {
            return false;
        };
        self.shared
            .mirror
            .borrow()
            .gamepad_state
            .iter()
            .any(|(slot, state)| {
                *slot == pad
                    && state
                        .iter()
                        .any(|input| input.object.key_code() as u32 == key_code)
            })
    }

    fn get_supported_gamepad_key_codes(&self, pad: u32) -> Vec<u32> {
        let Some(pad) = user_input_type_from_value(pad) else {
            return Vec::new();
        };
        self.shared
            .mirror
            .borrow()
            .gamepad_state
            .iter()
            .find(|(slot, _)| *slot == pad)
            .map(|(_, state)| {
                state
                    .iter()
                    .map(|input| input.object.key_code() as u32)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn get_string_for_key_code(&self, key_code: u32) -> String {
        let Some(code) = KeyCode::from_value(key_code) else {
            return String::new();
        };
        self.service
            .try_borrow()
            .map(|service| service.get_string_for_key_code(code))
            .unwrap_or_else(|_| code.name().to_owned())
    }

    fn is_modifier_key_down(&self, modifier: u32) -> bool {
        let keys = &self.shared.mirror.borrow().keys;
        let down = |code: KeyCode| keys.iter().any(|input| input.object.key_code() == code);
        match modifier {
            0 => down(KeyCode::LeftShift) || down(KeyCode::RightShift),
            1 => down(KeyCode::LeftControl) || down(KeyCode::RightControl),
            2 => down(KeyCode::LeftAlt) || down(KeyCode::RightAlt),
            3 => down(KeyCode::LeftMeta) || down(KeyCode::RightMeta),
            _ => false,
        }
    }

    fn get_focused_text_box(&self) -> Option<u64> {
        self.shared.mirror.borrow().focused_text_box
    }

    fn get_navigation_gamepads(&self) -> Vec<u32> {
        self.shared
            .mirror
            .borrow()
            .navigation_gamepads
            .iter()
            .map(|pad| pad.value())
            .collect()
    }

    fn is_navigation_gamepad(&self, pad: u32) -> bool {
        user_input_type_from_value(pad).is_some_and(|pad| {
            self.shared
                .mirror
                .borrow()
                .navigation_gamepads
                .contains(&pad)
        })
    }

    fn set_navigation_gamepad(&self, pad: u32, enabled: bool) {
        if let Some(pad) = user_input_type_from_value(pad) {
            self.mutate(ServiceMutation::NavigationGamepad(pad, enabled));
        }
    }

    fn mouse_behavior(&self) -> u32 {
        self.shared.mirror.borrow().mouse_behavior as u32
    }

    fn set_mouse_behavior(&self, behavior: u32) -> Result<(), InputProviderError> {
        let behavior =
            mouse_behavior_from_value(behavior).ok_or(InputProviderError::InvalidValue {
                kind: "MouseBehavior",
                value: behavior,
            })?;
        self.mutate(ServiceMutation::MouseBehavior(behavior));
        Ok(())
    }

    fn mouse_icon_enabled(&self) -> bool {
        self.mouse_icon_enabled.get()
    }

    fn set_mouse_icon_enabled(&self, enabled: bool) {
        self.mouse_icon_enabled.set(enabled);
    }

    fn player_mouse_icon(&self) -> String {
        self.player_mouse_icon.borrow().clone()
    }

    fn set_player_mouse_icon(&self, icon: &str) {
        *self.player_mouse_icon.borrow_mut() = icon.to_owned();
    }

    fn mouse_delta_sensitivity(&self) -> f32 {
        self.shared.mirror.borrow().mouse_delta_sensitivity
    }

    fn set_mouse_delta_sensitivity(&self, sensitivity: f32) {
        self.mutate(ServiceMutation::MouseDeltaSensitivity(sensitivity));
    }

    fn mouse_enabled(&self) -> bool {
        self.shared.mirror.borrow().mouse_enabled
    }

    fn set_mouse_enabled(&self, enabled: bool) {
        self.mutate(ServiceMutation::MouseEnabled(enabled));
    }

    fn keyboard_enabled(&self) -> bool {
        self.shared.mirror.borrow().keyboard_enabled
    }

    fn set_keyboard_enabled(&self, enabled: bool) {
        self.mutate(ServiceMutation::KeyboardEnabled(enabled));
    }

    fn touch_enabled(&self) -> bool {
        self.shared.mirror.borrow().touch_enabled
    }

    fn set_touch_enabled(&self, enabled: bool) {
        self.mutate(ServiceMutation::TouchEnabled(enabled));
    }

    fn touch_screen_enabled(&self) -> bool {
        self.touch_screen.get()
    }

    fn gamepad_enabled(&self) -> bool {
        self.shared.mirror.borrow().gamepad_enabled
    }

    fn set_gamepads_enabled(&self, enabled: bool) {
        self.mutate(ServiceMutation::GamepadsEnabled(enabled));
    }

    fn bind_action(
        &self,
        name: &str,
        handler: InputActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: Vec<ActionInputView>,
    ) -> Result<(), InputProviderError> {
        self.bind_mapped(name, handler, create_touch_button, priority, inputs, false)
    }

    fn bind_core_action(
        &self,
        name: &str,
        handler: InputActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: Vec<ActionInputView>,
    ) -> Result<(), InputProviderError> {
        self.bind_mapped(name, handler, create_touch_button, priority, inputs, true)
    }

    fn unbind_action(&self, name: &str) {
        self.service
            .borrow_mut()
            .context_action()
            .unbind_action(name);
        self.refresh();
    }

    fn unbind_core_action(&self, name: &str) {
        self.service
            .borrow_mut()
            .context_action()
            .unbind_core_action(name);
        self.refresh();
    }

    fn unbind_all_actions(&self) {
        self.service
            .borrow_mut()
            .context_action()
            .unbind_all_actions();
        self.refresh();
    }

    fn get_bound_action_info(&self, name: &str) -> Option<BoundActionInfoView> {
        self.shared
            .mirror
            .borrow()
            .bound_actions
            .iter()
            .find(|info| info.name == name)
            .cloned()
    }

    fn get_all_bound_action_info(&self) -> Vec<BoundActionInfoView> {
        self.shared.mirror.borrow().bound_actions.clone()
    }
}

impl InputRuntime {
    /// Snapshots the state a window backend needs for cursor, lock and IME.
    pub(crate) fn window_state(&self) -> WindowInputState {
        let dom = Rc::clone(&self.shared.dom);
        let (
            window_focused,
            mouse_behavior,
            mouse_locked,
            mouse_position,
            focused,
            core_ui_keyboard_focus,
        ) = {
            let mut service = self.service.borrow_mut();
            let core_ui_keyboard_focus = service.core_ui_has_keyboard_focus();
            (
                service.is_window_focused(),
                service.mouse_behavior(),
                service.is_effectively_locked(),
                service.get_mouse_location(),
                service
                    .get_focused_text_box()
                    .map(rbx_input::GuiTargetId::get),
                core_ui_keyboard_focus,
            )
        };
        let (mouse_icon, mouse_icon_override) = user_input_icon_state(&dom);
        let text_box = focused.and_then(|id| {
            let instance = dom.instance(Ref::new(id)?)?;
            (instance.class_name() == "TextBox").then(|| FocusedTextBoxState {
                text: instance_string(&instance, "Text").unwrap_or_default(),
                cursor_position: instance_i32(&instance, "CursorPosition").unwrap_or(-1),
                selection_start: instance_i32(&instance, "SelectionStart").unwrap_or(-1),
                absolute_position: instance_vector2(&instance, "AbsolutePosition")
                    .unwrap_or(Vector2::ZERO),
                absolute_size: instance_vector2(&instance, "AbsoluteSize").unwrap_or(Vector2::ZERO),
                multiline: bool_property(&instance, "MultiLine").unwrap_or(false),
            })
        });
        WindowInputState {
            window_focused,
            mouse_behavior,
            mouse_locked,
            mouse_position,
            mouse_icon_enabled: self.mouse_icon_enabled.get(),
            mouse_icon,
            player_mouse_icon: self.player_mouse_icon.borrow().clone(),
            mouse_icon_override,
            core_ui_keyboard_focus,
            text_box,
            gui_inset: self.gui_inset.get(),
        }
    }

    /// The selected text of the focused player `TextBox`, if any.
    pub(crate) fn text_box_selection(&self) -> Option<String> {
        let id = self
            .service
            .try_borrow()
            .ok()?
            .get_focused_text_box()?
            .get();
        let dom = self.shared.dom();
        let instance = dom.instance(Ref::new(id)?)?;
        if instance.class_name() != "TextBox" {
            return None;
        }
        FocusedTextBoxState {
            text: instance_string(&instance, "Text")?,
            cursor_position: instance_i32(&instance, "CursorPosition").unwrap_or(-1),
            selection_start: instance_i32(&instance, "SelectionStart").unwrap_or(-1),
            absolute_position: Vector2::ZERO,
            absolute_size: Vector2::ZERO,
            multiline: bool_property(&instance, "MultiLine").unwrap_or(false),
        }
        .selection_text()
    }

    fn convert_event(&self, event: InputEvent) -> InputEventView {
        match event {
            InputEvent::InputObjectChanged { input, property } => {
                InputEventView::InputObjectChanged {
                    input: self.object(&input),
                    property: map_property(property),
                }
            }
            InputEvent::InputBegan {
                input,
                game_processed_event,
            } => InputEventView::InputBegan {
                input: self.object(&input),
                game_processed_event,
            },
            InputEvent::InputChanged {
                input,
                game_processed_event,
            } => InputEventView::InputChanged {
                input: self.object(&input),
                game_processed_event,
            },
            InputEvent::InputEnded {
                input,
                game_processed_event,
            } => InputEventView::InputEnded {
                input: self.object(&input),
                game_processed_event,
            },
            InputEvent::TouchStarted {
                touch,
                game_processed_event,
            } => InputEventView::TouchStarted {
                touch: self.object(&touch),
                game_processed_event,
            },
            InputEvent::TouchMoved {
                touch,
                game_processed_event,
            } => InputEventView::TouchMoved {
                touch: self.object(&touch),
                game_processed_event,
            },
            InputEvent::TouchEnded {
                touch,
                game_processed_event,
            } => InputEventView::TouchEnded {
                touch: self.object(&touch),
                game_processed_event,
            },
            InputEvent::TouchTap {
                touch_positions,
                game_processed_event,
            } => InputEventView::TouchTap {
                touch_positions,
                game_processed_event,
            },
            InputEvent::TouchTapInWorld {
                position,
                processed_by_ui,
            } => InputEventView::TouchTapInWorld {
                position,
                processed_by_ui,
            },
            InputEvent::TouchLongPress {
                touch_positions,
                state,
                game_processed_event,
            } => InputEventView::TouchLongPress {
                touch_positions,
                state: state.value(),
                game_processed_event,
            },
            InputEvent::TouchDrag {
                drag_direction,
                number_of_touches,
                game_processed_event,
            } => InputEventView::TouchDrag {
                drag_direction: drag_direction as u32,
                number_of_touches,
                game_processed_event,
            },
            InputEvent::TouchSwipe {
                swipe_direction,
                number_of_touches,
                game_processed_event,
            } => InputEventView::TouchSwipe {
                swipe_direction: swipe_direction as u32,
                number_of_touches,
                game_processed_event,
            },
            InputEvent::TouchPan {
                touch_positions,
                total_translation,
                velocity,
                state,
                game_processed_event,
            } => InputEventView::TouchPan {
                touch_positions,
                total_translation,
                velocity,
                state: state.value(),
                game_processed_event,
            },
            InputEvent::TouchPinch {
                touch_positions,
                scale,
                velocity,
                state,
                game_processed_event,
            } => InputEventView::TouchPinch {
                touch_positions,
                scale,
                velocity,
                state: state.value(),
                game_processed_event,
            },
            InputEvent::TouchRotate {
                touch_positions,
                rotation,
                velocity,
                state,
                game_processed_event,
            } => InputEventView::TouchRotate {
                touch_positions,
                rotation,
                velocity,
                state: state.value(),
                game_processed_event,
            },
            InputEvent::PointerAction {
                wheel,
                pan,
                pinch,
                game_processed_event,
            } => InputEventView::PointerAction {
                wheel,
                pan,
                pinch,
                game_processed_event,
            },
            InputEvent::GamepadConnected { gamepad } => InputEventView::GamepadConnected {
                gamepad: gamepad.value(),
            },
            InputEvent::GamepadDisconnected { gamepad } => InputEventView::GamepadDisconnected {
                gamepad: gamepad.value(),
            },
            InputEvent::UserInputServicePropertyChanged { property } => {
                InputEventView::UserInputServicePropertyChanged { property }
            }
            InputEvent::LastInputTypeChanged { last_input_type } => {
                InputEventView::LastInputTypeChanged {
                    last_input_type: last_input_type.value(),
                }
            }
            InputEvent::PreferredInputChanged { preferred_input } => {
                InputEventView::PreferredInputChanged {
                    preferred_input: preferred_input as u32,
                }
            }
            InputEvent::TextBoxFocused { text_box } => InputEventView::TextBoxFocused {
                text_box: text_box.get(),
            },
            InputEvent::TextBoxFocusReleased { text_box } => InputEventView::TextBoxFocusReleased {
                text_box: text_box.get(),
            },
            InputEvent::WindowFocused => InputEventView::WindowFocused,
            InputEvent::WindowFocusReleased => InputEventView::WindowFocusReleased,
        }
    }
}

/// The shared view for one input object.
fn object_rc(
    objects: &RefCell<HashMap<InputObject, Weak<ScriptInputObject>>>,
    input: &InputObject,
) -> Rc<ScriptInputObject> {
    let existing = objects.borrow().get(input).and_then(Weak::upgrade);
    if let Some(existing) = existing {
        return existing;
    }
    let object = Rc::new(ScriptInputObject {
        object: input.clone(),
    });
    let mut map = objects.borrow_mut();
    // Drop entries the script layer no longer holds so a long session does
    // not pin every input object it has ever seen.
    map.retain(|_, weak| weak.strong_count() > 0);
    map.insert(input.clone(), Rc::downgrade(&object));
    drop(map);
    object
}

fn apply_mutation(service: &mut UserInputService, mutation: ServiceMutation) {
    match mutation {
        ServiceMutation::MouseBehavior(behavior) => service.set_mouse_behavior(behavior),
        ServiceMutation::MouseDeltaSensitivity(sensitivity) => {
            service.set_mouse_delta_sensitivity(sensitivity);
        }
        ServiceMutation::MouseEnabled(enabled) => service.set_mouse_enabled(enabled),
        ServiceMutation::KeyboardEnabled(enabled) => service.set_keyboard_enabled(enabled),
        ServiceMutation::TouchEnabled(enabled) => service.set_touch_enabled(enabled),
        ServiceMutation::GamepadsEnabled(enabled) => service.set_gamepads_enabled(enabled),
        ServiceMutation::NavigationGamepad(pad, enabled) => {
            service.set_navigation_gamepad(pad, enabled);
        }
        ServiceMutation::CaptureFocus(_) | ServiceMutation::ReleaseFocus(_) => {}
        ServiceMutation::Select(target) => service.set_selected_object(target),
    }
}

/// Removes one identity from a suppression queue.
fn remove_suppression(queue: &RefCell<Vec<u64>>, id: u64) -> bool {
    let mut queue = queue.borrow_mut();
    if let Some(position) = queue.iter().position(|candidate| *candidate == id) {
        queue.remove(position);
        return true;
    }
    false
}

impl InputRuntime {
    /// Maps the GUI scene and lays it out with the deterministic font metrics
    /// the input layer uses, returning the resolved layout.
    fn gui_scene_layout(&self) -> (GuiScene, rbx_gui::GuiLayout) {
        let viewport = Viewport::desktop(self.shared.client_size.get(), self.gui_inset.get());
        let scene = GuiScene::from_dom_profiled(&self.shared.dom, viewport.size, None);
        let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
        (scene, layout)
    }
}

/// Whether `instance` is `root` or a descendant of it.
fn is_under(instance: &Instance, root: &Instance) -> bool {
    let target = root.referent();
    let mut current = Some(instance.clone());
    while let Some(node) = current {
        if node.referent() == target {
            return true;
        }
        current = node.parent();
    }
    false
}

/// The page referents of one `UIPageLayout` in layout order, with the page the
/// layout engine marked current.
fn page_nodes(
    layout: &rbx_gui::GuiLayout,
    layout_instance: &Instance,
) -> Option<(Vec<Ref>, Option<Ref>)> {
    let parent = layout_instance.parent()?;
    let parent_index = layout
        .nodes
        .iter()
        .position(|node| node.id.0 == parent.referent().get())?;
    let node = &layout.nodes[parent_index];
    let mut pages = Vec::new();
    let mut current = None;
    for &child_index in &node.children {
        let child = &layout.nodes[child_index];
        if let Some(index) = child.page_index
            && let Some(referent) = Ref::new(child.id.0)
        {
            pages.push((index, referent));
        }
        if child.page_current {
            current = Ref::new(child.id.0);
        }
    }
    pages.sort_by_key(|(index, _)| *index);
    Some((
        pages.into_iter().map(|(_, referent)| referent).collect(),
        current,
    ))
}

/// Converts one resolved object and its descendants into a layout tree node.
fn layout_tree_node(layout: &rbx_gui::GuiLayout, index: usize) -> Option<LayoutNodeTree> {
    let node = layout.nodes.get(index)?;
    let instance = Ref::new(node.id.0)?;
    let children = node
        .children
        .iter()
        .filter_map(|&child| layout_tree_node(layout, child))
        .collect();
    Some(LayoutNodeTree {
        instance,
        position: node.absolute_position,
        size: node.absolute_size,
        rotation: node.absolute_rotation,
        visible: node.visible,
        content_size: node.layout_content_size,
        children,
    })
}

impl GuiInteraction for InputRuntime {
    fn capture_text_box_focus(&self, object: Ref) {
        *self.direct_focus.borrow_mut() = Some(object);
        self.shared.suppressed_focus.borrow_mut().push(object.get());
        self.pending_mutations
            .borrow_mut()
            .push(ServiceMutation::CaptureFocus(object));
        self.apply_pending_mutations();
    }

    fn release_text_box_focus(&self, submitted: bool) {
        if let Some(focused) = *self.direct_focus.borrow_mut() {
            self.shared
                .suppressed_release
                .borrow_mut()
                .push(focused.get());
        }
        *self.direct_focus.borrow_mut() = None;
        self.pending_mutations
            .borrow_mut()
            .push(ServiceMutation::ReleaseFocus(submitted));
        self.apply_pending_mutations();
    }

    fn focused_text_box(&self) -> Option<Ref> {
        if let Some(direct) = *self.direct_focus.borrow() {
            return Some(direct);
        }
        let focused = self
            .service
            .try_borrow()
            .ok()
            .and_then(|service| service.get_focused_text_box())
            .map(rbx_input::GuiTargetId::get)
            .or_else(|| self.shared.mirror.borrow().focused_text_box);
        focused.and_then(Ref::new)
    }

    fn is_text_box_focused(&self, object: Ref) -> bool {
        self.focused_text_box() == Some(object)
    }

    fn set_selected_object(&self, object: Option<Ref>) {
        let target = object.and_then(|referent| self.shared.resolve_target(referent));
        self.shared.set_selected(target.clone());
        self.pending_mutations
            .borrow_mut()
            .push(ServiceMutation::Select(target));
        self.apply_pending_mutations();
    }

    fn gui_objects_at_position(&self, root: Ref, point: Vector2) -> Vec<Ref> {
        let Some(root_instance) = self.shared.dom.instance(root) else {
            return Vec::new();
        };
        let (scene, layout) = self.gui_scene_layout();
        let point = point + self.gui_inset.get();
        let ids = match scene.world_camera() {
            Some(camera) => layout.hit_ids_with_world(camera, point),
            None => layout.hit_ids(point),
        };
        ids.into_iter()
            .filter_map(|id| {
                let instance = scene.instance(id)?;
                if is_under(instance, &root_instance) {
                    Ref::new(id.0)
                } else {
                    None
                }
            })
            .collect()
    }

    fn layer_gui_objects_at_position(&self, layer: Ref, point: Vector2) -> Vec<Ref> {
        let (_scene, layout) = self.gui_scene_layout();
        let Some(index) = layout
            .layers
            .iter()
            .position(|resolved| resolved.id.0 == layer.get())
        else {
            return Vec::new();
        };
        let origin = layout.layers[index].canvas.min();
        layout
            .hit_test_layer(index, origin + point)
            .into_iter()
            .filter_map(|node| Ref::new(node.id.0))
            .collect()
    }

    fn layout_node_tree(&self, layer: Ref) -> Option<LayoutNodeTree> {
        let (_scene, layout) = self.gui_scene_layout();
        let index = layout
            .layers
            .iter()
            .position(|resolved| resolved.id.0 == layer.get())?;
        let canvas = layout.layers[index].canvas;
        let size = Vector2::new(canvas.width(), canvas.height());
        let children = layout
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.layer == index && node.parent.is_none())
            .filter_map(|(node_index, _)| layout_tree_node(&layout, node_index))
            .collect();
        Some(LayoutNodeTree {
            instance: layer,
            position: canvas.min(),
            size,
            rotation: 0.0,
            visible: true,
            content_size: size,
            children,
        })
    }

    fn page_layout_state(&self, layout: Ref) -> Option<PageLayoutState> {
        let instance = self.shared.dom.instance(layout)?;
        let (_scene, resolved) = self.gui_scene_layout();
        let (pages, current) = page_nodes(&resolved, &instance)?;
        Some(PageLayoutState { pages, current })
    }

    fn navigate_page_layout(
        &self,
        layout: Ref,
        order: &[Ref],
        request: PageRequest,
    ) -> Result<PageChange, String> {
        let instance = self
            .shared
            .dom
            .instance(layout)
            .ok_or_else(|| "the UIPageLayout no longer exists".to_owned())?;
        let (_scene, resolved) = self.gui_scene_layout();
        let Some((engine_pages, current)) = page_nodes(&resolved, &instance) else {
            return Ok(PageChange::default());
        };
        let pages: Vec<Ref> = if order.is_empty() {
            engine_pages.clone()
        } else {
            order
                .iter()
                .copied()
                .filter(|page| engine_pages.contains(page))
                .collect()
        };
        if pages.is_empty() {
            return Ok(PageChange::default());
        }
        let current_index = current
            .and_then(|page| pages.iter().position(|candidate| *candidate == page))
            .unwrap_or(0);
        let circular = matches!(instance.get_property("Circular"), Some(Variant::Bool(true)));
        let target = match request {
            PageRequest::Next => rbx_gui::next_page_index(current_index, pages.len(), circular)
                .unwrap_or(current_index),
            PageRequest::Previous => {
                rbx_gui::previous_page_index(current_index, pages.len(), circular)
                    .unwrap_or(current_index)
            }
            PageRequest::JumpTo(page) => pages
                .iter()
                .position(|candidate| *candidate == page)
                .ok_or_else(|| "JumpTo expects a page of this UIPageLayout".to_owned())?,
            PageRequest::JumpToIndex(index) => {
                rbx_gui::jump_page_index(index, pages.len()).unwrap_or(current_index)
            }
        };
        let next = pages[target];
        let previous = pages[current_index];
        let changed = next != previous;
        let _ = instance.load_property("CurrentPage", Variant::Ref(Some(next)));
        Ok(PageChange {
            current: Some(next),
            entered: if changed { vec![next] } else { Vec::new() },
            left: if changed { vec![previous] } else { Vec::new() },
        })
    }

    fn apply_layout_now(&self, _layout: Ref) -> Result<(), String> {
        let viewport = Viewport::desktop(self.shared.client_size.get(), self.gui_inset.get());
        let scene = GuiScene::from_dom_profiled(&self.shared.dom, viewport.size, None);
        let resolved = scene.layout(&viewport, &MonospaceFontMetrics::default());
        let mut written = 0;
        scene
            .sync_absolute_properties(&resolved)
            .map_err(|error| error.to_string())?;
        scene
            .sync_layer_properties(&viewport, &resolved, &mut written)
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// Reads `UserInputService.MouseIcon` and `OverrideMouseIconBehavior`.
fn user_input_icon_state(dom: &Dom) -> (String, u32) {
    let Some(service) = dom.root().get_service("UserInputService").ok().flatten() else {
        return (String::new(), 0);
    };
    let icon = instance_string(&service, "MouseIcon")
        .filter(|icon| !icon.is_empty())
        .or_else(|| instance_string(&service, "MouseIconContent"))
        .unwrap_or_default();
    let override_behavior = match service.get_property("OverrideMouseIconBehavior") {
        Some(Variant::Enum(rbx_variant::EnumValue(value))) => value,
        Some(Variant::Int32(value)) if value >= 0 => value as u32,
        _ => 0,
    };
    (icon, override_behavior)
}

/// Reads a string-like property from an instance.
fn instance_string(instance: &Instance, name: &str) -> Option<String> {
    match instance.get_property(name)? {
        Variant::String(value) => Some(value),
        Variant::ContentId(value) => Some(value.0),
        Variant::Content(rbx_variant::Content::Uri(value)) => Some(value),
        _ => None,
    }
}

/// Reads an integer property from an instance.
fn instance_i32(instance: &Instance, name: &str) -> Option<i32> {
    match instance.get_property(name)? {
        Variant::Int32(value) => Some(value),
        _ => None,
    }
}

/// Reads a `Vector2` property from an instance.
fn instance_vector2(instance: &Instance, name: &str) -> Option<Vector2> {
    match instance.get_property(name)? {
        Variant::Vector2(value) => Some(value),
        _ => None,
    }
}

fn map_property(property: InputObjectProperty) -> InputProperty {
    match property {
        InputObjectProperty::UserInputType => InputProperty::UserInputType,
        InputObjectProperty::KeyCode => InputProperty::KeyCode,
        InputObjectProperty::UserInputState => InputProperty::UserInputState,
        InputObjectProperty::Position => InputProperty::Position,
        InputObjectProperty::Delta => InputProperty::Delta,
    }
}

/// The default keyboard keys for one `Enum.PlayerActions` item.
///
/// The core character actions are what `ContextActionService` binds in the
/// default control module; a binding on an action fires for every key in its
/// default set. Items without a default (for example a future action) match
/// nothing.
fn player_action_keys(value: u32) -> &'static [KeyCode] {
    match value {
        0 => &[KeyCode::W, KeyCode::Up],    // CharacterForward
        1 => &[KeyCode::S, KeyCode::Down],  // CharacterBackward
        2 => &[KeyCode::A, KeyCode::Left],  // CharacterLeft
        3 => &[KeyCode::D, KeyCode::Right], // CharacterRight
        4 => &[KeyCode::Space],             // CharacterJump
        _ => &[],
    }
}

fn map_action_input(input: &ActionInput) -> ActionInputView {
    match input {
        ActionInput::Key(code) => ActionInputView::Key(*code as u32),
        ActionInput::UserInput(input_type) => ActionInputView::UserInput(input_type.value()),
    }
}

/// The engine view of one `rbx-input` object.
#[derive(Debug)]
struct ScriptInputObject {
    object: InputObject,
}

impl InputObjectView for ScriptInputObject {
    fn user_input_type(&self) -> u32 {
        self.object.user_input_type().value()
    }

    fn key_code(&self) -> u32 {
        self.object.key_code() as u32
    }

    fn user_input_state(&self) -> u32 {
        self.object.user_input_state().value()
    }

    fn position(&self) -> Vector3 {
        self.object.position()
    }

    fn delta(&self) -> Vector3 {
        self.object.delta()
    }

    fn set_user_input_type(&self, value: u32) {
        if let Some(input_type) = user_input_type_from_value(value) {
            self.object.set_user_input_type(input_type);
        }
    }

    fn set_key_code(&self, value: u32) {
        if let Some(key_code) = KeyCode::from_value(value) {
            self.object.set_key_code(key_code);
        }
    }

    fn set_user_input_state(&self, value: u32) {
        if let Some(state) = user_input_state_from_value(value) {
            self.object.set_user_input_state(state);
        }
    }

    fn set_position(&self, value: Vector3) {
        self.object.set_position(value);
    }

    fn set_delta(&self, value: Vector3) {
        self.object.set_delta(value);
    }
}

fn user_input_type_from_value(value: u32) -> Option<UserInputType> {
    Some(match value {
        0 => UserInputType::MouseButton1,
        1 => UserInputType::MouseButton2,
        2 => UserInputType::MouseButton3,
        3 => UserInputType::MouseWheel,
        4 => UserInputType::MouseMovement,
        7 => UserInputType::Touch,
        8 => UserInputType::Keyboard,
        9 => UserInputType::Focus,
        10 => UserInputType::Accelerometer,
        11 => UserInputType::Gyro,
        12 => UserInputType::Gamepad1,
        13 => UserInputType::Gamepad2,
        14 => UserInputType::Gamepad3,
        15 => UserInputType::Gamepad4,
        16 => UserInputType::Gamepad5,
        17 => UserInputType::Gamepad6,
        18 => UserInputType::Gamepad7,
        19 => UserInputType::Gamepad8,
        20 => UserInputType::TextInput,
        21 => UserInputType::InputMethod,
        22 => UserInputType::None,
        _ => return None,
    })
}

fn user_input_state_from_value(value: u32) -> Option<UserInputState> {
    Some(match value {
        0 => UserInputState::Begin,
        1 => UserInputState::Change,
        2 => UserInputState::End,
        3 => UserInputState::Cancel,
        4 => UserInputState::None,
        _ => return None,
    })
}

fn input_sink_from_value(value: u32) -> InputSink {
    match value {
        1 => InputSink::Activate,
        100 => InputSink::All,
        _ => InputSink::None,
    }
}

fn mouse_behavior_from_value(value: u32) -> Option<MouseBehavior> {
    Some(match value {
        0 => MouseBehavior::Default,
        1 => MouseBehavior::LockCenter,
        2 => MouseBehavior::LockCurrentPosition,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use rbx_dom::Dom;
    use rbx_input::{
        GuiDelivery, GuiHitTest, GuiPointer, GuiTarget, GuiTargetId, HostButtonState, HostEvent,
        HostMouseButton, MouseBehavior,
    };
    use rbx_script::InputProvider;

    use super::InputRuntime;
    use crate::engine::{PlaceClasses, ReflectionMetadata};

    /// A host-supplied tester that records every query the input layer makes.
    #[derive(Debug)]
    struct CountingGui {
        queries: Rc<Cell<usize>>,
    }

    impl GuiHitTest for CountingGui {
        fn hit_test(&mut self, _pointer: GuiPointer) -> Vec<GuiTarget> {
            self.queries.set(self.queries.get() + 1);
            Vec::new()
        }

        fn deliver(&mut self, _delivery: GuiDelivery<'_>) {}

        fn core_ui_consumes(&mut self, _input: &rbx_input::InputObject) -> bool {
            self.queries.set(self.queries.get() + 1);
            false
        }
    }

    #[test]
    fn window_state_reports_the_lock_cursor_sources_and_selection() {
        let dom = Dom::new(PlaceClasses::default());
        let service = dom
            .root()
            .get_service("UserInputService")
            .expect("service lookup")
            .expect("user input service");
        service
            .set_property(
                "MouseIcon",
                rbx_variant::Variant::ContentId(rbx_variant::ContentId("ui.png".to_owned())),
            )
            .expect("mouse icon");
        service
            .set_property(
                "OverrideMouseIconBehavior",
                rbx_variant::Variant::Enum(rbx_variant::EnumValue(1)),
            )
            .expect("override");
        let text_box = dom.new_instance("TextBox").expect("text box");
        text_box
            .set_property(
                "Text",
                rbx_variant::Variant::String("hello world".to_owned()),
            )
            .expect("text");
        text_box
            .set_property("CursorPosition", rbx_variant::Variant::Int32(6))
            .expect("cursor");
        text_box
            .set_property("SelectionStart", rbx_variant::Variant::Int32(1))
            .expect("selection");
        let runtime = InputRuntime::new(dom.into(), Rc::new(ReflectionMetadata::default()));
        runtime.set_client_size(rbx_math::Vector2::new(200.0, 100.0));
        runtime
            .service
            .borrow_mut()
            .set_mouse_behavior(MouseBehavior::LockCenter);
        runtime.set_player_mouse_icon("player.png");
        let state = runtime.window_state();
        assert!(state.window_focused);
        assert!(state.mouse_locked);
        assert_eq!(state.mouse_behavior, MouseBehavior::LockCenter);
        assert_eq!(state.mouse_position, rbx_math::Vector2::new(100.0, 50.0));
        assert_eq!(state.mouse_icon, "ui.png");
        assert_eq!(state.player_mouse_icon, "player.png");
        assert_eq!(state.mouse_icon_override, 1);
        assert!(state.text_box.is_none());

        runtime
            .service
            .borrow_mut()
            .capture_text_box_focus(GuiTarget {
                id: GuiTargetId::new(text_box.referent().get()),
                is_text_box: true,
                ..GuiTarget::default()
            });
        let state = runtime.window_state();
        let focused = state.text_box.expect("focused text box");
        assert_eq!(focused.text, "hello world");
        assert_eq!(focused.cursor_position, 6);
        assert_eq!(focused.selection_start, 1);
        assert_eq!(focused.selection_text().as_deref(), Some("hello"));
        assert_eq!(runtime.text_box_selection().as_deref(), Some("hello"));
    }

    #[test]
    fn a_host_gui_override_survives_an_input_batch() {
        let dom = Dom::new(PlaceClasses::default());
        let runtime = InputRuntime::new(dom.into(), Rc::new(ReflectionMetadata::default()));
        let queries = Rc::new(Cell::new(0));
        runtime.set_gui_test(Box::new(CountingGui {
            queries: Rc::clone(&queries),
        }));
        runtime.push([HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Down,
        }]);
        assert!(runtime.dispatch_frame(0.0).expect("dispatch"));
        assert!(
            queries.get() > 0,
            "the built-in monospace rebuild replaced the host GUI tester"
        );
    }
}
