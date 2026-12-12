//! The V1–V14 vectors of `docs/spec/input.md`.
//!
//! The harness plays the role of the script host: GUI deliveries and
//! `ContextActionService` handler calls log synchronously, then the test
//! drains the ordered `UserInputService` event list. Each vector's lines are
//! dispatched as separate batches unless the vector says otherwise.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rbx_input::*;
use rbx_math::{Vector2, Vector3};

#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>);

impl Log {
    fn new() -> Self {
        Self::default()
    }

    fn add(&self, line: impl Into<String>) {
        self.0.borrow_mut().push(line.into());
    }

    fn lines(&self) -> Vec<String> {
        self.0.borrow().clone()
    }
}

#[derive(Clone)]
struct FakeObject {
    name: &'static str,
    min: Vector2,
    max: Vector2,
    target: GuiTarget,
    visible: bool,
    log_began: bool,
    log_changed: bool,
    log_ended: bool,
    log_click: bool,
    log_activated: bool,
    log_secondary: bool,
}

impl FakeObject {
    fn new(id: u64, name: &'static str, min: Vector2, max: Vector2) -> Self {
        let target = GuiTarget {
            id: GuiTargetId::new(id),
            screen_gui: 1,
            ..GuiTarget::default()
        };
        Self {
            name,
            min,
            max,
            target,
            visible: true,
            log_began: false,
            log_changed: false,
            log_ended: false,
            log_click: false,
            log_activated: false,
            log_secondary: false,
        }
    }

    fn sink(mut self, sink: InputSink) -> Self {
        self.target.input_sink = sink;
        self
    }

    fn button(mut self) -> Self {
        self.target.is_button = true;
        self
    }

    fn text_box(mut self) -> Self {
        self.target.is_text_box = true;
        self
    }

    fn active(mut self) -> Self {
        self.target.active = true;
        self
    }

    fn modal(mut self) -> Self {
        self.target.modal = true;
        self
    }

    fn scrollable(mut self) -> Self {
        self.target.wheel_scrollable = true;
        self
    }

    fn gesture_handler(mut self) -> Self {
        self.target.gesture_handler = true;
        self
    }

    fn logs(mut self, began: bool, changed: bool, ended: bool) -> Self {
        self.log_began = began;
        self.log_changed = changed;
        self.log_ended = ended;
        self
    }

    fn logs_activation(mut self) -> Self {
        self.log_click = true;
        self.log_activated = true;
        self.log_secondary = true;
        self
    }

    fn contains(&self, point: Vector2) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }
}

type World = Rc<RefCell<Vec<FakeObject>>>;

struct FakeGui {
    objects: World,
    log: Log,
    core_keyboard: Rc<Cell<bool>>,
}

impl FakeGui {
    fn new(log: &Log) -> (Self, World, Rc<Cell<bool>>) {
        let objects: World = Rc::new(RefCell::new(Vec::new()));
        let core_keyboard = Rc::new(Cell::new(false));
        (
            Self {
                objects: objects.clone(),
                log: log.clone(),
                core_keyboard: core_keyboard.clone(),
            },
            objects,
            core_keyboard,
        )
    }

    fn find(objects: &[FakeObject], id: GuiTargetId) -> Option<&FakeObject> {
        objects.iter().find(|object| object.target.id == id)
    }
}

impl GuiHitTest for FakeGui {
    fn hit_test(&mut self, pointer: GuiPointer) -> Vec<GuiTarget> {
        let objects = self.objects.borrow();
        objects
            .iter()
            .rev()
            .filter(|object| object.visible && object.contains(pointer.position))
            .map(|object| object.target.clone())
            .collect()
    }

    fn deliver(&mut self, delivery: GuiDelivery<'_>) {
        let objects = self.objects.borrow();
        match delivery {
            GuiDelivery::InputBegan { target, input } => {
                if let Some(object) = Self::find(&objects, target.id)
                    && object.log_began
                {
                    self.log.add(format!(
                        "{}.InputBegan:{}",
                        object.name,
                        input.user_input_type().name()
                    ));
                }
            }
            GuiDelivery::InputChanged { target, input } => {
                if let Some(object) = Self::find(&objects, target.id)
                    && object.log_changed
                {
                    self.log.add(format!(
                        "{}.InputChanged:{}",
                        object.name,
                        input.user_input_type().name()
                    ));
                }
            }
            GuiDelivery::InputEnded { target, input } => {
                if let Some(object) = Self::find(&objects, target.id)
                    && object.log_ended
                {
                    self.log.add(format!(
                        "{}.InputEnded:{}",
                        object.name,
                        input.user_input_type().name()
                    ));
                }
            }
            GuiDelivery::ButtonClicked { target, .. } => {
                if let Some(object) = Self::find(&objects, target.id)
                    && object.log_click
                {
                    self.log.add(format!("{}.MouseButton1Click", object.name));
                }
            }
            GuiDelivery::ButtonActivated { target, .. } => {
                if let Some(object) = Self::find(&objects, target.id)
                    && object.log_activated
                {
                    self.log.add(format!("{}.Activated", object.name));
                }
            }
            GuiDelivery::SecondaryActivated { target, .. } => {
                if let Some(object) = Self::find(&objects, target.id)
                    && object.log_secondary
                {
                    self.log.add(format!("{}.SecondaryActivated", object.name));
                }
            }
            GuiDelivery::ButtonDown { .. }
            | GuiDelivery::ButtonUp { .. }
            | GuiDelivery::TextInput { .. }
            | GuiDelivery::KeyRepeat { .. }
            | GuiDelivery::SelectionChanged { .. } => {}
            GuiDelivery::TextBoxFocused { .. } => self.log.add("TextBox.Focused"),
            GuiDelivery::TextBoxFocusReleased { enter_pressed, .. } => {
                self.log.add(format!("TextBox.FocusLost:{enter_pressed}"));
            }
        }
    }

    fn has_modal_button(&self) -> bool {
        self.objects
            .borrow()
            .iter()
            .any(|object| object.visible && object.target.modal)
    }

    fn core_ui_has_keyboard_focus(&mut self) -> bool {
        self.core_keyboard.get()
    }
}

fn client(log: &Log, world: &World, capabilities: DeviceCapabilities) -> UserInputService {
    let mut service = UserInputService::new(capabilities);
    let (mut gui, _, _) = FakeGui::new(log);
    gui.objects = world.clone();
    service.set_gui(Box::new(gui));
    service.set_client_size(Vector2::new(1920.0, 1080.0));
    service.set_gui_inset(Vector2::new(0.0, 36.0));
    service
}

fn touch_device() -> DeviceCapabilities {
    DeviceCapabilities {
        touch_screen: true,
        keyboard_mouse: true,
        gamepads: true,
    }
}

fn parse_client(log: &Log, capabilities: DeviceCapabilities) -> (UserInputService, World) {
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let service = client(log, &world, capabilities);
    (service, world)
}

fn key(physical: HostKey, down: bool) -> HostEvent {
    HostEvent::Key {
        physical,
        state: if down {
            HostButtonState::Down
        } else {
            HostButtonState::Up
        },
        repeat: false,
    }
}

fn key_repeat(physical: HostKey) -> HostEvent {
    HostEvent::Key {
        physical,
        state: HostButtonState::Down,
        repeat: true,
    }
}

fn touch(id: u64, phase: HostTouchPhase, x: f32, y: f32) -> HostEvent {
    HostEvent::Touch { id, phase, x, y }
}

fn mouse_move(x: f32, y: f32, dx: f32, dy: f32) -> HostEvent {
    HostEvent::CursorMove { x, y, dx, dy }
}

fn mouse_button(button: HostMouseButton, down: bool) -> HostEvent {
    HostEvent::MouseButton {
        button,
        state: if down {
            HostButtonState::Down
        } else {
            HostButtonState::Up
        },
    }
}

fn pad_button(slot: u8, button: HostGamepadButton, value: f32) -> HostEvent {
    HostEvent::GamepadButton {
        slot,
        button,
        value,
    }
}

fn pad_axis(slot: u8, axis: HostGamepadAxis, value: f32) -> HostEvent {
    HostEvent::GamepadAxis { slot, axis, value }
}

fn fmt_scalar(value: f32) -> String {
    if value == value.trunc() && value.abs() < 1.0e9 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn fmt2(value: Vector2) -> String {
    format!("({}, {})", fmt_scalar(value.x), fmt_scalar(value.y))
}

fn fmt3(value: Vector3) -> String {
    format!(
        "({}, {}, {})",
        fmt_scalar(value.x),
        fmt_scalar(value.y),
        fmt_scalar(value.z)
    )
}

fn drain(service: &mut UserInputService) -> Vec<InputEvent> {
    service.drain_events()
}

fn drain_simple(service: &mut UserInputService, log: &Log) {
    for event in drain(service) {
        match event {
            InputEvent::InputBegan {
                game_processed_event,
                ..
            } => log.add(format!("UIS.InputBegan:{game_processed_event}")),
            InputEvent::InputChanged {
                game_processed_event,
                ..
            } => log.add(format!("UIS.InputChanged:{game_processed_event}")),
            InputEvent::InputEnded {
                game_processed_event,
                ..
            } => log.add(format!("UIS.InputEnded:{game_processed_event}")),
            _ => {}
        }
    }
}

fn action_handler(log: &Log, name: &'static str, result: ContextActionResult) -> ActionHandler {
    let log = log.clone();
    Box::new(move |call: &ActionCall<'_>| {
        log.add(format!("{name}:{}", call.input_state.name()));
        result
    })
}

#[test]
fn v1_input_object_identity_and_lifecycle_for_one_touch() {
    let log = Log::new();
    let (mut service, _world) = parse_client(&log, touch_device());
    let mut first: Option<InputObject> = None;
    let mut lines = Vec::new();

    fn mark(
        lines: &mut Vec<String>,
        first: &mut Option<InputObject>,
        label: &str,
        input: &InputObject,
    ) {
        let same = match first {
            None => {
                *first = Some(input.clone());
                true
            }
            Some(stored) => stored.ptr_eq(input),
        };
        lines.push(format!(
            "{label} {} {} {} {} {same}",
            input.user_input_state().name(),
            input.user_input_type().name(),
            fmt3(input.position()),
            fmt3(input.delta())
        ));
    }

    let events = [
        (0.0, touch(7, HostTouchPhase::Start, 100.0, 100.0)),
        (16.0, touch(7, HostTouchPhase::Move, 120.0, 130.0)),
        (32.0, touch(7, HostTouchPhase::End, 0.0, 0.0)),
    ];
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        for event in service.drain_events() {
            match event {
                InputEvent::InputObjectChanged { input, property } => match property {
                    InputObjectProperty::Position => {
                        lines.push(format!("Changed Position {}", fmt3(input.position())));
                    }
                    InputObjectProperty::Delta => {
                        lines.push(format!("Changed Delta {}", fmt3(input.delta())));
                    }
                    InputObjectProperty::UserInputState => {
                        lines.push(format!("Changed State {}", input.user_input_state().name()));
                    }
                    _ => {}
                },
                InputEvent::InputBegan { input, .. } => {
                    mark(&mut lines, &mut first, "InputBegan", &input);
                }
                InputEvent::InputChanged { input, .. } => {
                    mark(&mut lines, &mut first, "InputChanged", &input);
                }
                InputEvent::InputEnded { input, .. } => {
                    mark(&mut lines, &mut first, "InputEnded", &input);
                }
                _ => {}
            }
        }
    }

    assert_eq!(
        lines,
        vec![
            "InputBegan Begin Touch (100, 64, 0) (0, 0, 0) true",
            "Changed Position (120, 94, 0)",
            "Changed Delta (20, 30, 0)",
            "Changed State Change",
            "InputChanged Change Touch (120, 94, 0) (20, 30, 0) true",
            "Changed Delta (0, 0, 0)",
            "Changed State End",
            "InputEnded End Touch (120, 94, 0) (0, 0, 0) true",
        ]
    );

    // A second contact gets a new object even though the first ended.
    service
        .dispatch_batch(40.0, &[touch(8, HostTouchPhase::Start, 50.0, 50.0)])
        .unwrap();
    let second = service
        .drain_events()
        .into_iter()
        .find_map(|event| match event {
            InputEvent::InputBegan { input, .. } => Some(input),
            _ => None,
        })
        .expect("second contact begins");
    assert!(!first.expect("first contact").ptr_eq(&second));
}

#[test]
fn v2_gui_cas_uis_order_and_gui_sinking() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    world.borrow_mut().push(
        FakeObject::new(
            1,
            "frame",
            Vector2::new(0.0, -36.0),
            Vector2::new(400.0, 364.0),
        )
        .sink(InputSink::None)
        .logs(true, true, true),
    );
    world.borrow_mut().push(
        FakeObject::new(
            2,
            "button",
            Vector2::new(400.0, -36.0),
            Vector2::new(500.0, 14.0),
        )
        .sink(InputSink::Activate)
        .button()
        .logs(true, false, true)
        .logs_activation(),
    );
    let mut service = client(&log, &world, DeviceCapabilities::default());
    {
        let cas = service.context_action();
        cas.bind_action(
            "MouseAction",
            action_handler(&log, "CAS", ContextActionResult::Sink),
            false,
            [ActionInput::user_input(UserInputType::MouseButton1)],
        );
    }

    let events = [
        mouse_move(50.0, 50.0, 0.0, 0.0),
        mouse_button(HostMouseButton::Left, true),
        mouse_button(HostMouseButton::Left, false),
        mouse_move(450.0, 25.0, 400.0, -25.0),
        mouse_button(HostMouseButton::Left, true),
        mouse_button(HostMouseButton::Left, false),
    ];
    for (index, event) in events.into_iter().enumerate() {
        let time = index as f32 * 10.0;
        service.dispatch_batch(time, &[event]).unwrap();
        drain_simple(&mut service, &log);
    }

    // Section 3.6.3 requires the movement over the button to still reach
    // UserInputService with `false`; the vector's expected list omits that
    // line, so it is asserted here as well.
    assert_eq!(
        log.lines(),
        vec![
            "frame.InputChanged:MouseMovement",
            "UIS.InputChanged:false",
            "frame.InputBegan:MouseButton1",
            "CAS:Begin",
            "UIS.InputBegan:true",
            "frame.InputEnded:MouseButton1",
            "CAS:End",
            "UIS.InputEnded:true",
            "UIS.InputChanged:false",
            "button.InputBegan:MouseButton1",
            "UIS.InputBegan:true",
            "button.InputEnded:MouseButton1",
            "button.MouseButton1Click",
            "button.Activated",
            "UIS.InputEnded:true",
        ]
    );
}

#[test]
fn v3_cas_priority_stack_order_and_pass_sink() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    {
        let cas = service.context_action();
        cas.bind_action(
            "mediumPass",
            action_handler(&log, "mediumPass", ContextActionResult::Pass),
            false,
            [ActionInput::key(KeyCode::F)],
        );
        cas.bind_action(
            "mediumSink",
            action_handler(&log, "mediumSink", ContextActionResult::Sink),
            false,
            [ActionInput::key(KeyCode::F)],
        );
        cas.bind_action_at_priority(
            "highPass",
            action_handler(&log, "highPass", ContextActionResult::Pass),
            false,
            3000,
            [ActionInput::key(KeyCode::F)],
        );
        cas.bind_action_at_priority(
            "lowSink",
            action_handler(&log, "lowSink", ContextActionResult::Sink),
            false,
            1000,
            [ActionInput::key(KeyCode::F)],
        );
        cas.bind_action(
            "lifoOld",
            action_handler(&log, "lifoOld", ContextActionResult::Sink),
            false,
            [ActionInput::key(KeyCode::G)],
        );
        cas.bind_action(
            "lifoNew",
            action_handler(&log, "lifoNew", ContextActionResult::Sink),
            false,
            [ActionInput::key(KeyCode::G)],
        );
        cas.bind_action_at_priority(
            "highOld",
            action_handler(&log, "highOld", ContextActionResult::Pass),
            false,
            3000,
            [ActionInput::key(KeyCode::H)],
        );
        cas.bind_action(
            "mediumNew",
            action_handler(&log, "mediumNew", ContextActionResult::Sink),
            false,
            [ActionInput::key(KeyCode::H)],
        );
    }

    let sequence = [
        ("F", 0.0),
        ("F", 10.0),
        ("G", 20.0),
        ("G", 30.0),
        ("H", 40.0),
        ("H", 50.0),
    ];
    for (index, (name, time)) in sequence.into_iter().enumerate() {
        let physical = match name {
            "F" => HostKey::KeyF,
            "G" => HostKey::KeyG,
            _ => HostKey::KeyH,
        };
        service
            .dispatch_batch(time, &[key(physical, index % 2 == 0)])
            .unwrap();
        for event in service.drain_events() {
            if let InputEvent::InputBegan {
                game_processed_event,
                ..
            } = event
            {
                log.add(format!("UIS.InputBegan:{game_processed_event}"));
            }
        }
    }

    assert_eq!(
        log.lines(),
        vec![
            "highPass:Begin",
            "mediumSink:Begin",
            "UIS.InputBegan:true",
            "highPass:End",
            "mediumSink:End",
            "lifoNew:Begin",
            "UIS.InputBegan:true",
            "lifoNew:End",
            "highOld:Begin",
            "mediumNew:Begin",
            "UIS.InputBegan:true",
            "highOld:End",
            "mediumNew:End",
        ]
    );
}

fn cas_identity_handler(log: &Log, name: &'static str) -> ActionHandler {
    let log = log.clone();
    Box::new(move |call: &ActionCall<'_>| {
        log.add(format!(
            "{name}:{}:{}:{}",
            call.input_state.name(),
            call.input_object.user_input_type().name(),
            call.input_object.key_code().name()
        ));
        ContextActionResult::Sink
    })
}

#[test]
fn v4_cancellation_of_an_in_progress_action() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service.context_action().bind_action(
        "hold",
        cas_identity_handler(&log, "hold"),
        false,
        [ActionInput::key(KeyCode::F)],
    );
    service
        .dispatch_batch(0.0, &[key(HostKey::KeyF, true)])
        .unwrap();
    drain_simple(&mut service, &log);
    service.context_action().bind_action_at_priority(
        "steal",
        cas_identity_handler(&log, "steal"),
        false,
        3000,
        [ActionInput::key(KeyCode::F)],
    );
    service
        .dispatch_batch(100.0, &[key(HostKey::KeyF, false)])
        .unwrap();
    drain_simple(&mut service, &log);
    assert_eq!(
        log.lines(),
        vec![
            "hold:Begin:Keyboard:F",
            "UIS.InputBegan:true",
            "hold:Cancel:None:None",
            "steal:End:Keyboard:F",
            "UIS.InputEnded:true",
        ]
    );

    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service.context_action().bind_action(
        "hold",
        cas_identity_handler(&log, "hold"),
        false,
        [ActionInput::key(KeyCode::F)],
    );
    service
        .dispatch_batch(0.0, &[key(HostKey::KeyF, true)])
        .unwrap();
    drain_simple(&mut service, &log);
    service.context_action().unbind_action("hold");
    service
        .dispatch_batch(100.0, &[key(HostKey::KeyF, false)])
        .unwrap();
    drain_simple(&mut service, &log);
    assert_eq!(
        log.lines(),
        vec![
            "hold:Begin:Keyboard:F",
            "UIS.InputBegan:true",
            "hold:Cancel:None:None",
            "UIS.InputEnded:true",
        ]
    );
}

#[test]
fn core_binding_is_removed_only_by_unbind_core_action() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service.context_action().bind_core_action(
        "core",
        cas_identity_handler(&log, "core"),
        false,
        0,
        [ActionInput::key(KeyCode::Tab)],
    );
    // A place-facing unbind never removes a protected core binding...
    service.context_action().unbind_action("core");
    service
        .dispatch_batch(0.0, &[key(HostKey::Tab, true)])
        .unwrap();
    drain_simple(&mut service, &log);
    assert!(
        log.lines()
            .iter()
            .any(|line| line.starts_with("core:Begin")),
        "the core binding still dispatches: {:?}",
        log.lines()
    );
    service
        .dispatch_batch(100.0, &[key(HostKey::Tab, false)])
        .unwrap();
    drain_simple(&mut service, &log);

    // ...but the core script's own UnbindCoreAction does.
    service.context_action().unbind_core_action("core");
    let lines = log.lines().len();
    service
        .dispatch_batch(200.0, &[key(HostKey::Tab, true)])
        .unwrap();
    drain_simple(&mut service, &log);
    assert!(
        !log.lines()[lines..]
            .iter()
            .any(|line| line.starts_with("core:")),
        "the removed core binding no longer dispatches"
    );
}

#[test]
fn v5_text_box_focus_consumes_keyboard_input() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service.context_action().bind_action(
        "A",
        Box::new({
            let log = log.clone();
            move |_call: &ActionCall<'_>| {
                log.add("CAS.A");
                ContextActionResult::Sink
            }
        }),
        false,
        [ActionInput::key(KeyCode::A)],
    );
    let target = GuiTarget {
        id: GuiTargetId::new(1),
        is_text_box: true,
        ..GuiTarget::default()
    };
    service.capture_text_box_focus(target);
    for event in service.drain_events() {
        if let InputEvent::TextBoxFocused { .. } = event {
            log.add("UIS.TextBoxFocused");
        }
    }

    let events = [
        (0.0, key(HostKey::KeyA, true)),
        (10.0, key(HostKey::KeyA, false)),
        (20.0, key(HostKey::Enter, true)),
        (30.0, key(HostKey::Enter, false)),
        (40.0, key(HostKey::KeyB, true)),
        (50.0, key(HostKey::KeyB, false)),
    ];
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        for event in service.drain_events() {
            match event {
                InputEvent::TextBoxFocused { .. } => log.add("UIS.TextBoxFocused"),
                InputEvent::TextBoxFocusReleased { .. } => log.add("UIS.TextBoxFocusReleased"),
                InputEvent::InputBegan {
                    input,
                    game_processed_event,
                } => log.add(format!(
                    "UIS.InputBegan:{}:{game_processed_event}",
                    input.key_code().name()
                )),
                _ => {}
            }
        }
    }

    assert_eq!(
        log.lines(),
        vec![
            "TextBox.Focused",
            "UIS.TextBoxFocused",
            "UIS.InputBegan:A:true",
            "TextBox.FocusLost:true",
            "UIS.TextBoxFocusReleased",
            "UIS.InputBegan:Return:true",
            "UIS.InputBegan:B:false",
        ]
    );
}

#[test]
fn v6_keyboard_mapping() {
    let cases = [
        (HostKey::KeyA, Some((KeyCode::A, UserInputType::Keyboard))),
        (
            HostKey::Digit1,
            Some((KeyCode::One, UserInputType::Keyboard)),
        ),
        (
            HostKey::ShiftLeft,
            Some((KeyCode::LeftShift, UserInputType::Keyboard)),
        ),
        (
            HostKey::ControlRight,
            Some((KeyCode::RightControl, UserInputType::Keyboard)),
        ),
        (
            HostKey::AltLeft,
            Some((KeyCode::LeftAlt, UserInputType::Keyboard)),
        ),
        (
            HostKey::MetaRight,
            Some((KeyCode::RightMeta, UserInputType::Keyboard)),
        ),
        (
            HostKey::Numpad7,
            Some((KeyCode::KeypadSeven, UserInputType::Keyboard)),
        ),
        (
            HostKey::NumpadEnter,
            Some((KeyCode::KeypadEnter, UserInputType::Keyboard)),
        ),
        (
            HostKey::Enter,
            Some((KeyCode::Return, UserInputType::Keyboard)),
        ),
        (HostKey::F12, Some((KeyCode::F12, UserInputType::Keyboard))),
        (HostKey::F16, None),
        (
            HostKey::PrintScreen,
            Some((KeyCode::Print, UserInputType::Keyboard)),
        ),
        (
            HostKey::IntlBackslash,
            Some((KeyCode::BackSlash, UserInputType::Keyboard)),
        ),
        (HostKey::MediaPlayPause, None),
    ];
    for (physical, expected) in cases {
        let log = Log::new();
        let world: World = Rc::new(RefCell::new(Vec::new()));
        let mut service = client(&log, &world, DeviceCapabilities::default());
        service.dispatch_batch(0.0, &[key(physical, true)]).unwrap();
        let begun: Vec<InputObject> = service
            .drain_events()
            .into_iter()
            .filter_map(|event| match event {
                InputEvent::InputBegan { input, .. } => Some(input),
                _ => None,
            })
            .collect();
        match expected {
            None => assert!(begun.is_empty(), "unexpected event for {physical:?}"),
            Some((key_code, input_type)) => {
                assert_eq!(begun.len(), 1, "physical={physical:?}");
                assert_eq!(begun[0].key_code(), key_code);
                assert_eq!(begun[0].user_input_type(), input_type);
            }
        }
    }

    // Auto-repeat is not a new input, and key queries follow the held set.
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service
        .dispatch_batch(0.0, &[key(HostKey::KeyA, true)])
        .unwrap();
    let began = service
        .drain_events()
        .into_iter()
        .filter(|event| matches!(event, InputEvent::InputBegan { .. }))
        .count();
    assert_eq!(began, 1);
    service
        .dispatch_batch(5.0, &[key_repeat(HostKey::KeyA)])
        .unwrap();
    assert!(service.drain_events().is_empty());
    assert!(service.is_key_down(KeyCode::A));
    assert_eq!(service.get_keys_pressed().len(), 1);
    service
        .dispatch_batch(10.0, &[key(HostKey::KeyA, false)])
        .unwrap();
    assert!(!service.is_key_down(KeyCode::A));
    assert!(service.get_keys_pressed().is_empty());
}

#[test]
fn v7_mouse_lock_delta_and_sensitivity() {
    let log = Log::new();
    let (mut service, world) = parse_client(&log, DeviceCapabilities::default());
    let mut lines: Vec<String> = Vec::new();
    let dump = |service: &UserInputService, tag: &str, lines: &mut Vec<String>| {
        lines.push(format!(
            "{tag}:loc={}:delta={}",
            fmt2(service.get_mouse_location()),
            fmt2(service.get_mouse_delta())
        ));
    };
    let apply =
        |service: &mut UserInputService, time: f32, event: HostEvent, lines: &mut Vec<String>| {
            service.dispatch_batch(time, &[event]).unwrap();
            for event in service.drain_events() {
                if let InputEvent::InputChanged {
                    input,
                    game_processed_event,
                } = event
                    && input.user_input_type() == UserInputType::MouseMovement
                {
                    lines.push(format!(
                        "UIS.InputChanged:pos={}:delta={}:p={game_processed_event}",
                        fmt3(input.position()),
                        fmt2(Vector2::new(input.delta().x, input.delta().y))
                    ));
                }
            }
        };

    service.set_mouse_behavior(MouseBehavior::LockCenter);
    service.set_mouse_delta_sensitivity(2.0);
    dump(&service, "locked1", &mut lines);
    apply(
        &mut service,
        0.0,
        mouse_move(960.0, 540.0, 10.0, 20.0),
        &mut lines,
    );
    dump(&service, "locked2", &mut lines);

    service.set_mouse_delta_sensitivity(0.0);
    apply(
        &mut service,
        16.0,
        mouse_move(960.0, 540.0, 10.0, 20.0),
        &mut lines,
    );
    dump(&service, "zeroSens", &mut lines);

    service.set_mouse_behavior(MouseBehavior::Default);
    service.set_mouse_delta_sensitivity(1.0);
    apply(
        &mut service,
        32.0,
        mouse_move(970.0, 560.0, 10.0, 20.0),
        &mut lines,
    );
    dump(&service, "free", &mut lines);

    assert_eq!(
        lines,
        vec![
            "locked1:loc=(960, 540):delta=(0, 0)",
            "UIS.InputChanged:pos=(960, 504, 0):delta=(20, 40):p=false",
            "locked2:loc=(960, 540):delta=(20, 40)",
            "UIS.InputChanged:pos=(960, 504, 0):delta=(0, 0):p=false",
            "zeroSens:loc=(960, 540):delta=(0, 0)",
            "UIS.InputChanged:pos=(970, 524, 0):delta=(10, 20):p=false",
            "free:loc=(970, 560):delta=(0, 0)",
        ]
    );

    // Modal override: visible Modal button while the right button is up.
    world.borrow_mut().push(
        FakeObject::new(9, "modal", Vector2::new(0.0, 0.0), Vector2::new(10.0, 10.0))
            .button()
            .modal(),
    );
    service.set_mouse_behavior(MouseBehavior::LockCenter);
    apply(
        &mut service,
        48.0,
        mouse_move(980.0, 570.0, 5.0, 5.0),
        &mut lines,
    );
    assert_eq!(
        lines.last().unwrap(),
        "UIS.InputChanged:pos=(980, 534, 0):delta=(5, 5):p=false"
    );
    assert_eq!(service.get_mouse_location(), Vector2::new(980.0, 570.0));
    assert_eq!(service.get_mouse_delta(), Vector2::ZERO);

    world.borrow_mut()[0].visible = false;
    apply(
        &mut service,
        64.0,
        mouse_move(1000.0, 580.0, 5.0, 5.0),
        &mut lines,
    );
    assert_eq!(
        lines.last().unwrap(),
        "UIS.InputChanged:pos=(960, 504, 0):delta=(5, 5):p=false"
    );
    assert_eq!(service.get_mouse_location(), Vector2::new(960.0, 540.0));
}

fn v8_lines(service: &mut UserInputService) -> Vec<String> {
    let mut lines = Vec::new();
    for event in service.drain_events() {
        match event {
            InputEvent::InputBegan {
                input,
                game_processed_event,
            } => lines.push(format!(
                "InputBegan:{}:{game_processed_event}",
                input.user_input_state().name()
            )),
            InputEvent::TouchStarted {
                game_processed_event,
                ..
            } => lines.push(format!("TouchStarted:{game_processed_event}")),
            InputEvent::InputEnded {
                input,
                game_processed_event,
            } => lines.push(format!(
                "InputEnded:{}:{game_processed_event}",
                input.user_input_state().name()
            )),
            InputEvent::TouchEnded {
                game_processed_event,
                ..
            } => lines.push(format!("TouchEnded:{game_processed_event}")),
            InputEvent::TouchTap {
                touch_positions,
                game_processed_event,
            } => lines.push(format!(
                "TouchTap:{}:{game_processed_event}",
                touch_positions.len()
            )),
            InputEvent::TouchTapInWorld {
                processed_by_ui, ..
            } => lines.push(format!("TouchTapInWorld:{processed_by_ui}")),
            _ => {}
        }
    }
    lines
}

#[test]
fn v8_touch_tap_and_gesture_sequence() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, touch_device());
    service
        .dispatch_batch(0.0, &[touch(1, HostTouchPhase::Start, 300.0, 400.0)])
        .unwrap();
    let mut lines = v8_lines(&mut service);
    service
        .dispatch_batch(100.0, &[touch(1, HostTouchPhase::End, 0.0, 0.0)])
        .unwrap();
    lines.extend(v8_lines(&mut service));
    assert_eq!(
        lines,
        vec![
            "InputBegan:Begin:false",
            "TouchStarted:false",
            "InputEnded:End:false",
            "TouchEnded:false",
            "TouchTap:1:false",
            "TouchTapInWorld:false",
        ]
    );

    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    world.borrow_mut().push(
        FakeObject::new(
            5,
            "button",
            Vector2::new(250.0, 350.0),
            Vector2::new(350.0, 450.0),
        )
        .button()
        .sink(InputSink::Activate)
        .logs_activation(),
    );
    let mut service = client(&log, &world, touch_device());
    service
        .dispatch_batch(0.0, &[touch(1, HostTouchPhase::Start, 300.0, 400.0)])
        .unwrap();
    for line in v8_lines(&mut service) {
        log.add(line);
    }
    service
        .dispatch_batch(100.0, &[touch(1, HostTouchPhase::End, 0.0, 0.0)])
        .unwrap();
    for line in v8_lines(&mut service) {
        log.add(line);
    }
    assert_eq!(
        log.lines(),
        vec![
            "InputBegan:Begin:true",
            "TouchStarted:true",
            "button.Activated",
            "InputEnded:End:true",
            "TouchEnded:true",
            "TouchTap:1:true",
        ]
    );
}

#[test]
fn v9_multi_touch_pinch() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, touch_device());
    let mut ids: Vec<InputObject> = Vec::new();
    let mut lines = Vec::new();

    let events = [
        (0.0, touch(1, HostTouchPhase::Start, 400.0, 400.0)),
        (10.0, touch(2, HostTouchPhase::Start, 500.0, 400.0)),
        (20.0, touch(1, HostTouchPhase::Move, 300.0, 400.0)),
        (30.0, touch(2, HostTouchPhase::Move, 600.0, 400.0)),
        (40.0, touch(2, HostTouchPhase::Move, 500.0, 500.0)),
        (50.0, touch(1, HostTouchPhase::End, 0.0, 0.0)),
        (60.0, touch(2, HostTouchPhase::End, 0.0, 0.0)),
    ];
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        for event in service.drain_events() {
            match event {
                InputEvent::InputBegan { input, .. } => {
                    ids.push(input);
                    lines.push(format!("begin:{}", ids.len()));
                }
                InputEvent::InputEnded { input, .. } => {
                    let index = ids
                        .iter()
                        .position(|known| known.ptr_eq(&input))
                        .expect("known contact")
                        + 1;
                    lines.push(format!("end:{index}"));
                }
                InputEvent::TouchPinch {
                    touch_positions,
                    state,
                    game_processed_event,
                    ..
                } => lines.push(format!(
                    "pinch:{}:{}:{game_processed_event}",
                    state.name(),
                    touch_positions.len()
                )),
                InputEvent::TouchRotate {
                    touch_positions,
                    state,
                    game_processed_event,
                    ..
                } => lines.push(format!(
                    "rotate:{}:{}:{game_processed_event}",
                    state.name(),
                    touch_positions.len()
                )),
                _ => {}
            }
        }
    }

    assert_eq!(
        lines,
        vec![
            "begin:1",
            "begin:2",
            "pinch:Begin:2:false",
            "pinch:Change:2:false",
            "pinch:Change:2:false",
            "rotate:Begin:2:false",
            "end:1",
            "pinch:End:2:false",
            "rotate:End:2:false",
            "end:2",
        ]
    );
}

fn v10_lines(service: &mut UserInputService) -> Vec<String> {
    let mut lines = Vec::new();
    for event in service.drain_events() {
        match event {
            InputEvent::GamepadConnected { gamepad } => {
                lines.push(format!("connected:{}", gamepad.name()));
            }
            InputEvent::GamepadDisconnected { gamepad } => {
                lines.push(format!("disconnected:{}", gamepad.name()));
            }
            InputEvent::InputBegan {
                input,
                game_processed_event,
            } => lines.push(format!(
                "begin:{}:{}:{game_processed_event}",
                input.key_code().name(),
                input.user_input_state().name()
            )),
            InputEvent::InputChanged {
                input,
                game_processed_event,
            } => lines.push(format!(
                "change:{}:{}:{game_processed_event}:{}",
                input.key_code().name(),
                input.user_input_state().name(),
                fmt3(input.position())
            )),
            InputEvent::InputEnded {
                input,
                game_processed_event,
            } => lines.push(format!(
                "end:{}:{}:{game_processed_event}",
                input.key_code().name(),
                input.user_input_state().name()
            )),
            _ => {}
        }
    }
    lines
}

#[test]
fn v10_gamepad_connect_buttons_trigger_and_disconnect() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    let events = [
        (
            0.0,
            HostEvent::GamepadConnected {
                slot: 1,
                kind: GamepadKind::Xbox,
            },
        ),
        (10.0, pad_button(1, HostGamepadButton::South, 1.0)),
        (20.0, pad_button(1, HostGamepadButton::South, 0.0)),
        (30.0, pad_axis(1, HostGamepadAxis::LeftX, 0.8)),
        (40.0, pad_axis(1, HostGamepadAxis::LeftX, 0.0)),
        (50.0, pad_button(1, HostGamepadButton::LeftTrigger, 0.5)),
        (55.0, pad_button(1, HostGamepadButton::LeftTrigger, 0.8)),
        (60.0, pad_button(1, HostGamepadButton::LeftTrigger, 0.0)),
        (70.0, pad_button(1, HostGamepadButton::South, 1.0)),
        (80.0, HostEvent::GamepadDisconnected { slot: 1 }),
    ];
    let mut lines = Vec::new();
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        lines.extend(v10_lines(&mut service));
        if time == 0.0 {
            assert_eq!(
                service.get_connected_gamepads(),
                vec![UserInputType::Gamepad1]
            );
            assert!(service.gamepad_supports(UserInputType::Gamepad1, KeyCode::ButtonA));
        }
        if time == 10.0 {
            assert!(service.is_gamepad_button_down(UserInputType::Gamepad1, KeyCode::ButtonA));
        }
        if time == 70.0 {
            assert!(service.is_gamepad_button_down(UserInputType::Gamepad1, KeyCode::ButtonA));
        }
    }
    assert!(service.get_connected_gamepads().is_empty());
    assert_eq!(
        lines,
        vec![
            "connected:Gamepad1",
            "begin:ButtonA:Begin:false",
            "end:ButtonA:End:false",
            "change:Thumbstick1:Change:false:(0.8, 0, 0)",
            "change:Thumbstick1:Change:false:(0, 0, 0)",
            "begin:ButtonL2:Begin:false",
            "change:ButtonL2:Change:false:(0, 0, 0.8)",
            "end:ButtonL2:End:false",
            "begin:ButtonA:Begin:false",
            "end:ButtonA:Cancel:false",
            "disconnected:Gamepad1",
        ]
    );
}

#[test]
fn v11_window_focus_loss_cancels_held_input() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    {
        let cas = service.context_action();
        cas.bind_action(
            "F",
            Box::new({
                let log = log.clone();
                move |call: &ActionCall<'_>| {
                    log.add(format!("CAS.F:{}", call.input_state.name()));
                    ContextActionResult::Sink
                }
            }),
            false,
            [ActionInput::key(KeyCode::F)],
        );
    }

    let events = [
        (0.0, key(HostKey::KeyF, true)),
        (10.0, mouse_button(HostMouseButton::Left, true)),
        (20.0, HostEvent::WindowFocus { focused: false }),
        (30.0, HostEvent::WindowFocus { focused: true }),
    ];
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        for event in service.drain_events() {
            match event {
                InputEvent::InputEnded {
                    input,
                    game_processed_event,
                } => log.add(format!(
                    "UIS.End:{}:{}:{game_processed_event}",
                    if input.key_code() == KeyCode::None {
                        input.user_input_type().name()
                    } else {
                        input.key_code().name()
                    },
                    input.user_input_state().name()
                )),
                InputEvent::WindowFocusReleased => log.add(format!(
                    "WindowFocusReleased:keys={}:mouse={}",
                    service.get_keys_pressed().len(),
                    service.get_mouse_buttons_pressed().len()
                )),
                _ => {}
            }
        }
    }
    assert_eq!(
        log.lines(),
        vec![
            "CAS.F:Begin",
            "CAS.F:Cancel",
            "UIS.End:F:Cancel:true",
            "UIS.End:MouseButton1:Cancel:false",
            "WindowFocusReleased:keys=0:mouse=0",
        ]
    );

    // The physically-held key stays suppressed until its next physical Up.
    service
        .dispatch_batch(40.0, &[key(HostKey::KeyF, false)])
        .unwrap();
    assert!(service.drain_events().is_empty());
    service
        .dispatch_batch(50.0, &[key(HostKey::KeyF, true)])
        .unwrap();
    let began = service
        .drain_events()
        .into_iter()
        .filter(|event| matches!(event, InputEvent::InputBegan { .. }))
        .count();
    assert_eq!(began, 1);
}

#[test]
fn v12_deferred_input_signals_observe_the_live_object() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    let batch = [
        mouse_move(100.0, 100.0, 0.0, 0.0),
        mouse_button(HostMouseButton::Left, true),
        mouse_button(HostMouseButton::Left, false),
    ];
    service.dispatch_batch(5.0, &batch).unwrap();
    // The script runs at the deferred drain, after the whole batch.
    let mut lines = Vec::new();
    for event in service.drain_events() {
        let (label, input, game_processed_event) = match event {
            InputEvent::InputBegan {
                input,
                game_processed_event,
            } => ("Began handler", input, game_processed_event),
            InputEvent::InputEnded {
                input,
                game_processed_event,
            } => ("End handler", input, game_processed_event),
            _ => continue,
        };
        lines.push(format!(
            "{label}:state={}:pos={}:gpe={game_processed_event}",
            input.user_input_state().name(),
            fmt3(input.position())
        ));
    }
    assert_eq!(
        lines,
        vec![
            "Began handler:state=End:pos=(100, 64, 0):gpe=false",
            "End handler:state=End:pos=(100, 64, 0):gpe=false",
        ]
    );
}

#[test]
fn v13_last_input_type_and_preferred_input() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let capabilities = DeviceCapabilities {
        touch_screen: true,
        keyboard_mouse: false,
        gamepads: true,
    };
    let mut service = client(&log, &world, capabilities);
    let mut lines = vec![format!(
        "initial {} {}",
        service.preferred_input().name(),
        service.get_last_input_type().name()
    )];

    let events = [
        (0.0, touch(1, HostTouchPhase::Start, 100.0, 100.0)),
        (10.0, touch(1, HostTouchPhase::End, 0.0, 0.0)),
        (
            20.0,
            HostEvent::GamepadConnected {
                slot: 1,
                kind: GamepadKind::Xbox,
            },
        ),
        (30.0, pad_button(1, HostGamepadButton::South, 1.0)),
        (40.0, pad_button(1, HostGamepadButton::South, 0.0)),
        (50.0, HostEvent::GamepadDisconnected { slot: 1 }),
    ];
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        for event in service.drain_events() {
            match event {
                InputEvent::LastInputTypeChanged { last_input_type } => {
                    lines.push(format!("last {}", last_input_type.name()));
                }
                InputEvent::PreferredInputChanged { preferred_input } => {
                    lines.push(format!("preferred {}", preferred_input.name()));
                }
                _ => {}
            }
        }
    }
    assert_eq!(
        lines,
        vec![
            "initial Touch None",
            "last Touch",
            "last Gamepad1",
            "preferred Gamepad",
            "preferred Touch",
        ]
    );
}

#[test]
fn v14_mouse_buttons_wheel_and_mouse_queries() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, DeviceCapabilities::default());
    let events = [
        (0.0, mouse_move(100.0, 100.0, 0.0, 0.0)),
        (10.0, HostEvent::Wheel { notches: 1.0 }),
        (20.0, HostEvent::Wheel { notches: -2.0 }),
        (30.0, mouse_button(HostMouseButton::Left, true)),
        (40.0, mouse_button(HostMouseButton::Left, false)),
    ];
    let mut lines = Vec::new();
    for (time, event) in events {
        service.dispatch_batch(time, &[event]).unwrap();
        for event in service.drain_events() {
            let (label, input, processed) = match event {
                InputEvent::InputBegan {
                    input,
                    game_processed_event,
                } => ("Began", input, game_processed_event),
                InputEvent::InputChanged {
                    input,
                    game_processed_event,
                } => ("Changed", input, game_processed_event),
                InputEvent::InputEnded {
                    input,
                    game_processed_event,
                } => ("Ended", input, game_processed_event),
                _ => continue,
            };
            lines.push(format!(
                "{label}:{}:Z={}:p={processed}",
                input.user_input_type().name(),
                fmt_scalar(input.position().z)
            ));
        }
        if time == 30.0 {
            assert_eq!(service.get_mouse_buttons_pressed().len(), 1);
            assert!(service.is_mouse_button_pressed(UserInputType::MouseButton1));
        }
        if time == 40.0 {
            assert!(service.get_mouse_buttons_pressed().is_empty());
            assert!(!service.is_mouse_button_pressed(UserInputType::MouseButton1));
        }
    }
    assert!(!service.is_mouse_button_pressed(UserInputType::MouseWheel));
    assert!(!service.is_mouse_button_pressed(UserInputType::Touch));
    assert!(!service.is_mouse_button_pressed(UserInputType::Keyboard));
    assert_eq!(
        lines,
        vec![
            "Changed:MouseMovement:Z=0:p=false",
            "Changed:MouseWheel:Z=1:p=false",
            "Changed:MouseWheel:Z=-1:p=false",
            "Changed:MouseWheel:Z=-1:p=false",
            "Began:MouseButton1:Z=0:p=false",
            "Ended:MouseButton1:Z=0:p=false",
        ]
    );
}

#[test]
fn long_press_uses_the_gesture_processing_rule() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    world.borrow_mut().push(
        FakeObject::new(
            7,
            "surface",
            Vector2::new(250.0, 350.0),
            Vector2::new(350.0, 450.0),
        )
        .active()
        .gesture_handler(),
    );
    let mut service = client(&log, &world, touch_device());
    service
        .dispatch_batch(0.0, &[touch(1, HostTouchPhase::Start, 300.0, 400.0)])
        .unwrap();
    let began = service.drain_events();
    assert!(began.iter().any(|event| matches!(
        event,
        InputEvent::InputBegan {
            game_processed_event: true,
            ..
        }
    )));

    // An empty batch advances gesture time and starts the long press.
    service.dispatch_batch(500.0, &[]).unwrap();
    let mut long_press = Vec::new();
    for event in service.drain_events() {
        if let InputEvent::TouchLongPress {
            state,
            game_processed_event,
            touch_positions,
        } = event
        {
            long_press.push((state, game_processed_event, touch_positions.len()));
        }
    }
    assert_eq!(long_press, vec![(UserInputState::Begin, true, 1)]);

    service
        .dispatch_batch(600.0, &[touch(1, HostTouchPhase::End, 0.0, 0.0)])
        .unwrap();
    let mut ended = Vec::new();
    for event in service.drain_events() {
        match event {
            InputEvent::TouchLongPress {
                state,
                game_processed_event,
                ..
            } => ended.push((state, game_processed_event)),
            InputEvent::TouchEnded {
                game_processed_event,
                ..
            } => ended.push((UserInputState::End, game_processed_event)),
            _ => {}
        }
    }
    assert_eq!(
        ended,
        vec![(UserInputState::End, true), (UserInputState::End, true)]
    );
}

#[test]
fn drag_swipe_and_pan_are_ordered() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    let mut service = client(&log, &world, touch_device());
    service
        .dispatch_batch(0.0, &[touch(1, HostTouchPhase::Start, 100.0, 100.0)])
        .unwrap();
    service.drain_events();

    service
        .dispatch_batch(10.0, &[touch(1, HostTouchPhase::Move, 200.0, 100.0)])
        .unwrap();
    let moved: Vec<String> = service
        .drain_events()
        .into_iter()
        .filter_map(|event| match event {
            InputEvent::TouchDrag {
                drag_direction,
                number_of_touches,
                game_processed_event,
            } => Some(format!(
                "drag:{}:{number_of_touches}:{game_processed_event}",
                drag_direction.name()
            )),
            InputEvent::TouchPan {
                state,
                touch_positions,
                game_processed_event,
                ..
            } => Some(format!(
                "pan:{}:{}:{game_processed_event}",
                state.name(),
                touch_positions.len()
            )),
            _ => None,
        })
        .collect();
    assert_eq!(moved, vec!["drag:Right:1:false", "pan:Begin:1:false"]);

    service
        .dispatch_batch(50.0, &[touch(1, HostTouchPhase::End, 0.0, 0.0)])
        .unwrap();
    let released: Vec<String> = service
        .drain_events()
        .into_iter()
        .filter_map(|event| match event {
            InputEvent::TouchSwipe {
                swipe_direction,
                number_of_touches,
                game_processed_event,
            } => Some(format!(
                "swipe:{}:{number_of_touches}:{game_processed_event}",
                swipe_direction.name()
            )),
            InputEvent::TouchPan {
                state,
                touch_positions,
                game_processed_event,
                ..
            } => Some(format!(
                "pan:{}:{}:{game_processed_event}",
                state.name(),
                touch_positions.len()
            )),
            InputEvent::TouchTap { .. } => Some("tap".to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(released, vec!["swipe:Right:1:false", "pan:End:1:false"]);
}

#[test]
fn wheel_and_active_objects_set_the_processed_flag() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    world.borrow_mut().push(
        FakeObject::new(
            1,
            "scroller",
            Vector2::new(0.0, 0.0),
            Vector2::new(300.0, 300.0),
        )
        .scrollable(),
    );
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service
        .dispatch_batch(0.0, &[mouse_move(100.0, 100.0, 0.0, 0.0)])
        .unwrap();
    let movement = service.drain_events();
    assert!(movement.iter().any(|event| matches!(
        event,
        InputEvent::InputChanged {
            game_processed_event: false,
            ..
        }
    )));
    service
        .dispatch_batch(10.0, &[HostEvent::Wheel { notches: 1.0 }])
        .unwrap();
    assert!(service.drain_events().iter().any(|event| matches!(
        event,
        InputEvent::InputChanged {
            game_processed_event: true,
            ..
        }
    )));

    world.borrow_mut().push(
        FakeObject::new(
            2,
            "active",
            Vector2::new(0.0, 0.0),
            Vector2::new(300.0, 300.0),
        )
        .active(),
    );
    service
        .dispatch_batch(20.0, &[mouse_move(100.0, 100.0, 1.0, 1.0)])
        .unwrap();
    assert!(service.drain_events().iter().any(|event| matches!(
        event,
        InputEvent::InputChanged {
            game_processed_event: true,
            ..
        }
    )));
}

#[test]
fn clicking_a_text_box_focuses_it_and_consumes_the_click() {
    let log = Log::new();
    let world: World = Rc::new(RefCell::new(Vec::new()));
    world.borrow_mut().push(
        FakeObject::new(
            11,
            "box",
            Vector2::new(0.0, 0.0),
            Vector2::new(200.0, 200.0),
        )
        .text_box(),
    );
    let mut service = client(&log, &world, DeviceCapabilities::default());
    service
        .dispatch_batch(0.0, &[mouse_move(100.0, 100.0, 0.0, 0.0)])
        .unwrap();
    service.drain_events();
    service
        .dispatch_batch(1.0, &[mouse_button(HostMouseButton::Left, true)])
        .unwrap();
    for event in service.drain_events() {
        match event {
            InputEvent::TextBoxFocused { .. } => log.add("UIS.TextBoxFocused"),
            InputEvent::InputBegan {
                game_processed_event,
                ..
            } => log.add(format!("UIS.InputBegan:{game_processed_event}")),
            _ => {}
        }
    }
    service
        .dispatch_batch(10.0, &[mouse_button(HostMouseButton::Left, false)])
        .unwrap();
    for event in service.drain_events() {
        if let InputEvent::InputEnded {
            game_processed_event,
            ..
        } = event
        {
            log.add(format!("UIS.InputEnded:{game_processed_event}"));
        }
    }
    assert_eq!(service.get_focused_text_box(), Some(GuiTargetId::new(11)));

    service
        .dispatch_batch(20.0, &[key(HostKey::KeyA, true)])
        .unwrap();
    assert!(service.drain_events().iter().any(|event| matches!(
        event,
        InputEvent::InputBegan {
            game_processed_event: true,
            ..
        }
    )));
    assert_eq!(
        log.lines(),
        vec![
            "TextBox.Focused",
            "UIS.TextBoxFocused",
            "UIS.InputBegan:true",
            "UIS.InputEnded:true",
        ]
    );
}
