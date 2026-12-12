//! The native default player controls.
//!
//! This module implements `docs/spec/humanoid-character.md` section 3.13: the
//! keyboard/mouse, gamepad and touch bindings that produce camera-relative
//! `Humanoid:Move` calls, the jump request and the click-to-move mode. It
//! reads the per-frame snapshot of the client input pipeline and the logical
//! `UserInputService` state, and it never installs a `PlayerModule` script.
//!
//! [`PlayerController`] also owns the default [`CameraController`] and the
//! [`ProceduralAnimator`], because the control mapping, the camera yaw and the
//! pose selection all share one frame's input state.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use rbx_dom::{Dom, Instance};
use rbx_input::{InputEvent, InputObject, KeyCode, UserInputType};
use rbx_math::{CFrame, Vector2, Vector3};
use rbx_script::{AnimProvider, CharacterService, QueryFilter};
use rbx_variant::{EnumValue, Ref, Variant};

use super::camera::{
    CAMERA_TYPE_CUSTOM, CAMERA_TYPE_ORBITAL, CameraBounds, CameraController, player_occlusion_mode,
};
use super::character::{self, state};
use super::humanoid::CharacterSystem;
use super::input::InputRuntime;
use super::physics::PhysicsWorldProvider;
use super::procedural_anim::ProceduralAnimator;

/// `HumanoidStateType.Jumping` value.
const JUMPING: u32 = state::JUMPING;
/// `HumanoidStateType.Running` value.
const RUNNING: u32 = state::RUNNING;
/// `HumanoidStateType.Landed` value.
const LANDED: u32 = state::LANDED;
/// The numeric parameters of the default controls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlConfig {
    /// Pointer-look scale in radians per pixel.
    pub mouse_sensitivity: f32,
    /// Key and stick look rate in radians per second at full deflection.
    pub look_rate: f32,
    /// D-pad zoom repeats per second while held.
    pub zoom_repeat_hz: f32,
    /// Default keyboard walk speed in studs/s.
    pub walk_speed: f32,
    /// Touch auto-jump cooldown in seconds.
    pub auto_jump_cooldown: f32,
    /// Forward auto-jump probe distance beyond the root footprint.
    pub auto_jump_probe: f32,
    /// Smallest touch drag treated as a virtual stick, in pixels.
    pub touch_deadzone: f32,
    /// Pixels of virtual-stick travel that mean full deflection.
    pub touch_range: f32,
    /// Fraction of the client width a movement-stick touch starts in.
    pub touch_stick_width: f32,
    /// Fraction of the client height a movement-stick touch starts below.
    pub touch_stick_height: f32,
    /// Fraction of the client width a jump touch starts above.
    pub touch_jump_width: f32,
    /// Fraction of the client height a jump touch starts below.
    pub touch_jump_height: f32,
    /// Click-to-move ray length in studs.
    pub click_ray_length: f32,
    /// Field of view used to unproject a click, in degrees.
    pub default_field_of_view: f32,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self {
            mouse_sensitivity: 0.005,
            look_rate: 2.0,
            zoom_repeat_hz: 10.0,
            walk_speed: 16.0,
            auto_jump_cooldown: 0.2,
            auto_jump_probe: 0.5,
            touch_deadzone: 6.0,
            touch_range: 72.0,
            touch_stick_width: 0.4,
            touch_stick_height: 0.5,
            touch_jump_width: 0.8,
            touch_jump_height: 0.6,
            click_ray_length: 4096.0,
            default_field_of_view: 70.0,
        }
    }
}

/// The `UserGameSettings` values that change the native controls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserControlSettings {
    /// `UserGameSettings.MouseSensitivity`, a multiplier on the base scale.
    pub mouse_sensitivity: f32,
    /// `UserGameSettings.CameraYInverted`.
    pub camera_y_inverted: bool,
    /// `Enum.ControlMode`: `1` is `MouseLockSwitch`.
    pub control_mode: u32,
    /// `Enum.RotationType`: `1` is `CameraRelative`.
    pub rotation_type: u32,
    /// `Enum.ComputerCameraMovementMode`.
    pub camera_mode: u32,
    /// `Enum.ComputerMovementMode`.
    pub movement_mode: u32,
}

impl Default for UserControlSettings {
    fn default() -> Self {
        Self {
            mouse_sensitivity: 1.0,
            camera_y_inverted: false,
            control_mode: 1,
            rotation_type: 0,
            camera_mode: 0,
            movement_mode: 0,
        }
    }
}

/// One gamepad's controls and held buttons for this frame.
#[derive(Debug, Clone, Default)]
struct PadSnapshot {
    slot: u32,
    controls: Vec<(KeyCode, Vector3)>,
    held: Vec<KeyCode>,
}

impl PadSnapshot {
    fn control(&self, code: KeyCode) -> Option<Vector3> {
        self.controls
            .iter()
            .find(|(key, _)| *key == code)
            .map(|(_, position)| *position)
    }

    fn held(&self, code: KeyCode) -> bool {
        self.held.contains(&code)
    }
}

/// One active touch contact.
#[derive(Debug, Clone, Default)]
struct TouchSnapshot {
    start: Vector2,
    current: Vector2,
}

/// The per-frame input state the controller consumes.
#[derive(Debug, Clone, Default)]
struct ControlSnapshot {
    keys: Vec<KeyCode>,
    mouse_buttons: Vec<UserInputType>,
    mouse_position: Vector2,
    mouse_motion: Vector2,
    wheel: f32,
    pads: Vec<PadSnapshot>,
    touches: Vec<TouchSnapshot>,
    tap_world: Option<Vector2>,
    text_box_focused: bool,
}

impl ControlSnapshot {
    fn pad_buttons(&self) -> HashSet<(u32, KeyCode)> {
        self.pads
            .iter()
            .flat_map(|pad| pad.held.iter().map(|code| (pad.slot, *code)))
            .collect()
    }
}

/// One touch contact tracked across frames.
#[derive(Debug, Clone)]
struct ActiveTouch {
    object: InputObject,
    start: Vector2,
    current: Vector2,
}

/// The input batch and processed-input bookkeeping of the controller.
#[derive(Debug, Default)]
struct InputTracker {
    processed_keys: HashSet<KeyCode>,
    processed_mouse: HashSet<UserInputType>,
    processed_pads: HashSet<(u32, KeyCode)>,
    touches: Vec<ActiveTouch>,
}

impl InputTracker {
    /// Builds this frame's control snapshot from the input runtime.
    fn track(&mut self, input: &InputRuntime) -> ControlSnapshot {
        let events = input.take_input_events();
        let mut mouse_motion = Vector2::ZERO;
        let mut wheel = 0.0;
        let mut tap_world = None;
        for event in &events {
            match event {
                InputEvent::InputBegan {
                    input,
                    game_processed_event,
                } => {
                    if *game_processed_event {
                        match input.user_input_type() {
                            UserInputType::Keyboard => {
                                self.processed_keys.insert(input.key_code());
                            }
                            UserInputType::MouseButton1
                            | UserInputType::MouseButton2
                            | UserInputType::MouseButton3 => {
                                self.processed_mouse.insert(input.user_input_type());
                            }
                            pad if is_gamepad(pad) => {
                                self.processed_pads.insert((pad.value(), input.key_code()));
                            }
                            _ => {}
                        }
                    }
                }
                InputEvent::InputEnded { input, .. } => match input.user_input_type() {
                    UserInputType::Keyboard => {
                        self.processed_keys.remove(&input.key_code());
                    }
                    UserInputType::MouseButton1
                    | UserInputType::MouseButton2
                    | UserInputType::MouseButton3 => {
                        self.processed_mouse.remove(&input.user_input_type());
                    }
                    pad if is_gamepad(pad) => {
                        self.processed_pads.remove(&(pad.value(), input.key_code()));
                    }
                    _ => {}
                },
                InputEvent::InputChanged {
                    input,
                    game_processed_event,
                } => {
                    if !*game_processed_event {
                        match input.user_input_type() {
                            UserInputType::MouseMovement => {
                                let delta = input.delta();
                                mouse_motion = mouse_motion + Vector2::new(delta.x, delta.y);
                            }
                            UserInputType::MouseWheel => wheel += input.delta().z,
                            _ => {}
                        }
                    }
                }
                InputEvent::TouchStarted {
                    touch,
                    game_processed_event,
                } => {
                    if *game_processed_event {
                        continue;
                    }
                    let position = touch.position();
                    self.touches.push(ActiveTouch {
                        object: touch.clone(),
                        start: Vector2::new(position.x, position.y),
                        current: Vector2::new(position.x, position.y),
                    });
                }
                InputEvent::TouchMoved {
                    touch,
                    game_processed_event,
                } => {
                    let position = touch.position();
                    if *game_processed_event {
                        self.touches.retain(|active| !active.object.ptr_eq(touch));
                        continue;
                    }
                    if let Some(active) = self
                        .touches
                        .iter_mut()
                        .find(|active| active.object.ptr_eq(touch))
                    {
                        active.current = Vector2::new(position.x, position.y);
                    }
                }
                InputEvent::TouchEnded { touch, .. } => {
                    self.touches.retain(|active| !active.object.ptr_eq(touch));
                }
                InputEvent::TouchTapInWorld {
                    position,
                    processed_by_ui,
                } => {
                    if !*processed_by_ui {
                        tap_world = Some(*position);
                    }
                }
                InputEvent::WindowFocusReleased => self.touches.clear(),
                _ => {}
            }
        }

        let (keys, mouse_buttons, mouse_position, pads, text_box_focused) =
            input.with_service(|service| {
                let keys = service
                    .get_keys_pressed()
                    .into_iter()
                    .map(|input| input.key_code())
                    .filter(|code| !self.processed_keys.contains(code))
                    .collect();
                let mouse_buttons = service
                    .get_mouse_buttons_pressed()
                    .into_iter()
                    .map(|input| input.user_input_type())
                    .filter(|button| !self.processed_mouse.contains(button))
                    .collect();
                let pads = service
                    .get_connected_gamepads()
                    .into_iter()
                    .map(|pad| {
                        let controls = service
                            .get_gamepad_state(pad)
                            .into_iter()
                            .map(|input| {
                                let position = input.position();
                                (input.key_code(), position)
                            })
                            .collect::<Vec<_>>();
                        let slot = pad.value();
                        let held = controls
                            .iter()
                            .filter(|(code, _)| {
                                service.is_gamepad_button_down(pad, *code)
                                    && !self.processed_pads.contains(&(slot, *code))
                            })
                            .map(|(code, _)| *code)
                            .collect();
                        PadSnapshot {
                            slot,
                            controls,
                            held,
                        }
                    })
                    .collect();
                (
                    keys,
                    mouse_buttons,
                    service.get_mouse_location(),
                    pads,
                    service.get_focused_text_box().is_some(),
                )
            });
        let touches = self
            .touches
            .iter()
            .map(|touch| TouchSnapshot {
                start: touch.start,
                current: touch.current,
            })
            .collect();
        ControlSnapshot {
            keys,
            mouse_buttons,
            mouse_position,
            mouse_motion,
            wheel,
            pads,
            touches,
            tap_world,
            text_box_focused,
        }
    }
}

/// Whether a `UserInputType` is one of the eight gamepad slots.
fn is_gamepad(value: UserInputType) -> bool {
    matches!(
        value,
        UserInputType::Gamepad1
            | UserInputType::Gamepad2
            | UserInputType::Gamepad3
            | UserInputType::Gamepad4
            | UserInputType::Gamepad5
            | UserInputType::Gamepad6
            | UserInputType::Gamepad7
            | UserInputType::Gamepad8
    )
}

/// `Player.DevComputerMovementMode.Scriptable`.
const MOVEMENT_SCRIPTABLE: u32 = 3;
/// `Player.DevComputerMovementMode.ClickToMove`.
const MOVEMENT_CLICK_TO_MOVE: u32 = 2;

/// One frame of input and world context handed to the controller.
pub(crate) struct ControllerFrame<'a> {
    /// The tree.
    pub dom: &'a Dom,
    /// The physics mirror, used by the camera and the click-to-move ray.
    pub physics: &'a RefCell<PhysicsWorldProvider>,
    /// The character controller, used for `Humanoid:Move` and state queries.
    pub characters: &'a Rc<RefCell<CharacterSystem>>,
    /// The animation provider, queried for script tracks.
    pub anim: &'a RefCell<dyn AnimProvider>,
    /// The client's input runtime for this frame.
    pub input: &'a InputRuntime,
    /// The client's local player.
    pub local_player: Option<Ref>,
    /// The simulated clock after the frame.
    pub time: f64,
    /// The frame delta in seconds.
    pub dt: f64,
}

/// The native default camera, controls and procedural animation of one host.
#[derive(Debug)]
pub struct PlayerController {
    camera: CameraController,
    animator: ProceduralAnimator,
    config: ControlConfig,
    previous_keys: HashSet<KeyCode>,
    previous_mouse: HashSet<UserInputType>,
    previous_pad_buttons: HashSet<(u32, KeyCode)>,
    zoom_repeat_at: f64,
    auto_jump_at: f64,
    camera_touch_last: Option<Vector2>,
    pinch: Option<(f32, f32)>,
    previous_character: Option<u64>,
    input_state: InputTracker,
    frame_dt: f32,
    last_client_size: Vector2,
    user: UserControlSettings,
    camera_type_applied: Option<u32>,
}

impl Default for PlayerController {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerController {
    /// A controller with the spec's default parameters.
    pub fn new() -> Self {
        Self {
            camera: CameraController::new(),
            animator: ProceduralAnimator::new(),
            config: ControlConfig::default(),
            previous_keys: HashSet::new(),
            previous_mouse: HashSet::new(),
            previous_pad_buttons: HashSet::new(),
            zoom_repeat_at: f64::NEG_INFINITY,
            auto_jump_at: f64::NEG_INFINITY,
            camera_touch_last: None,
            pinch: None,
            previous_character: None,
            input_state: InputTracker::default(),
            frame_dt: 0.0,
            last_client_size: Vector2::ZERO,
            user: UserControlSettings::default(),
            camera_type_applied: None,
        }
    }

    /// The default camera state.
    pub fn camera(&self) -> &CameraController {
        &self.camera
    }

    /// Mutable camera state, for host tooling and tests.
    pub fn camera_mut(&mut self) -> &mut CameraController {
        &mut self.camera
    }

    /// The procedural animator.
    pub fn animator(&self) -> &ProceduralAnimator {
        &self.animator
    }

    /// Mutable procedural animator, for host tooling and tests.
    pub fn animator_mut(&mut self) -> &mut ProceduralAnimator {
        &mut self.animator
    }

    /// The numeric control configuration.
    pub fn config(&self) -> &ControlConfig {
        &self.config
    }

    /// Replaces the numeric control configuration.
    pub fn set_config(&mut self, config: ControlConfig) {
        self.config = config;
    }

    /// Applies the user-facing settings that change the default controls.
    ///
    /// `mouse_sensitivity` is `UserGameSettings.MouseSensitivity`, a
    /// multiplier on [`ControlConfig::mouse_sensitivity`]. The mode values are
    /// the reflected enum values.
    pub fn set_user_settings(
        &mut self,
        mouse_sensitivity: f32,
        camera_y_inverted: bool,
        control_mode: u32,
        rotation_type: u32,
        camera_mode: u32,
        movement_mode: u32,
    ) {
        self.user = UserControlSettings {
            mouse_sensitivity: if mouse_sensitivity.is_finite() {
                mouse_sensitivity.max(0.0)
            } else {
                1.0
            },
            camera_y_inverted,
            control_mode,
            rotation_type,
            camera_mode,
            movement_mode,
        };
    }

    /// The user-facing settings the controller is applying.
    pub fn user_settings(&self) -> UserControlSettings {
        self.user
    }

    /// Radians of camera rotation per pixel of pointer motion.
    fn pointer_sensitivity(&self) -> f32 {
        self.config.mouse_sensitivity * self.user.mouse_sensitivity
    }

    /// Maps the saved computer camera mode onto the current camera's type.
    ///
    /// `Orbital` selects the engine camera type of the same name;
    /// `Classic`, `Follow` and `CameraToggle` use the custom follow camera.
    /// Only a camera type the controller itself applied is replaced, so a
    /// script that takes over the camera keeps control.
    fn apply_camera_mode(&mut self, dom: &Dom) {
        let wanted = match self.user.camera_mode {
            3 => CAMERA_TYPE_ORBITAL,
            1 | 2 | 4 => CAMERA_TYPE_CUSTOM,
            _ => return,
        };
        let Some(workspace) = dom.root().find_service("Workspace").ok().flatten() else {
            return;
        };
        let camera = match workspace.get_property("CurrentCamera") {
            Some(Variant::Ref(Some(referent))) => dom.instance(referent),
            _ => None,
        };
        let Some(camera) = camera else {
            return;
        };
        let current = enum_property(&camera, "CameraType").unwrap_or(CAMERA_TYPE_CUSTOM);
        if current == wanted {
            self.camera_type_applied = Some(wanted);
            return;
        }
        let replace = self.camera_type_applied == Some(current)
            || (wanted == CAMERA_TYPE_ORBITAL && current == CAMERA_TYPE_CUSTOM);
        if !replace {
            return;
        }
        dom.without_event_observer(|| {
            let _ = camera.load_property("CameraType", Variant::Enum(EnumValue(wanted)));
        });
        self.camera_type_applied = Some(wanted);
    }

    /// Runs only the procedural animator for one frame.
    ///
    /// A scripted `PlayerModule` owns the camera and movement mapping, but the
    /// procedural animation of the default character has no script
    /// equivalent, so the host keeps advancing it.
    pub(crate) fn update_animation(
        &mut self,
        dom: &Dom,
        characters: &Rc<RefCell<CharacterSystem>>,
        anim: &RefCell<dyn AnimProvider>,
        time: f64,
        dt: f64,
    ) {
        self.frame_dt = dt.max(0.0) as f32;
        let player_characters = player_characters(dom);
        self.animator.update(
            dom,
            &player_characters,
            &mut characters.borrow_mut(),
            anim,
            time,
            dt,
        );
    }

    /// Processes one frame after the scheduler frame has run.
    pub(crate) fn update(&mut self, frame: ControllerFrame<'_>) {
        self.frame_dt = frame.dt.max(0.0) as f32;
        self.last_client_size = frame.input.client_size();
        let input = self.input_state.track(frame.input);
        // A client does not run the physics step, so the mirror used by the
        // camera rays and the click probe must be reconciled here.
        frame.physics.borrow_mut().sync_tree();
        let Some(player_ref) = frame.local_player else {
            self.previous_keys = input.keys.iter().copied().collect();
            self.previous_mouse = input.mouse_buttons.iter().copied().collect();
            self.previous_pad_buttons = input.pad_buttons();
            return;
        };
        let Some(player) = frame.dom.instance(player_ref) else {
            return;
        };
        let starter_player = frame
            .dom
            .root()
            .find_service("StarterPlayer")
            .ok()
            .flatten();
        if starter_player
            .as_ref()
            .is_some_and(|starter| !bool_property(starter, "CreateDefaultPlayerModule", true))
        {
            return;
        }

        let character = character_ref(&player).and_then(|referent| frame.dom.instance(referent));
        let humanoid = character.as_ref().and_then(character::find_humanoid);
        let root = character.as_ref().and_then(character::find_root);
        let character_key = character.as_ref().map(|model| model.referent().get());
        if character_key != self.previous_character {
            self.previous_character = character_key;
            self.camera_touch_last = None;
            self.pinch = None;
        }

        let mut movement_mode = enum_property(&player, "DevComputerMovementMode").unwrap_or(0);
        if movement_mode == 0 {
            // `UserChoice` defers to the player's saved preference.
            movement_mode = match self.user.movement_mode {
                2 => MOVEMENT_CLICK_TO_MOVE,
                _ => 1,
            };
        }
        let camera_mode = enum_property(&player, "CameraMode").unwrap_or(0);
        self.apply_camera_mode(frame.dom);
        // The reflection dump stores a type-zero default for these fields;
        // the public defaults are 0.5 and 128, so a non-positive value is
        // treated as unset here.
        let min_zoom = float_property(&player, "CameraMinZoomDistance")
            .filter(|value| *value > 0.0)
            .unwrap_or(0.5);
        let max_zoom = float_property(&player, "CameraMaxZoomDistance")
            .filter(|value| *value > 0.0)
            .unwrap_or(128.0);
        let occlusion_mode = player_occlusion_mode(&player);
        let bounds = CameraBounds::new(min_zoom, max_zoom, occlusion_mode);
        // A freshly constructed Player carries the reflection default `false`
        // for `DevEnableMouseLock`; the public rule copies
        // `StarterPlayer.EnableMouseLockOption` (true) instead, so the starter
        // value also enables the toggle.
        let player_mouse_lock = bool_property(&player, "DevEnableMouseLock", false);
        let starter_mouse_lock = starter_player
            .as_ref()
            .is_none_or(|starter| bool_property(starter, "EnableMouseLockOption", true));
        let mouse_lock_allowed = player_mouse_lock || starter_mouse_lock;
        if mouse_lock_allowed && self.user.control_mode == 1 && !input.text_box_focused {
            let shift = input.keys.contains(&KeyCode::LeftShift)
                || input.keys.contains(&KeyCode::RightShift);
            let previous_shift = self.previous_keys.contains(&KeyCode::LeftShift)
                || self.previous_keys.contains(&KeyCode::RightShift);
            if shift && !previous_shift {
                self.camera.toggle_mouse_lock();
            }
        }
        let first_person_forced = camera_mode == 1;
        let camera_relative =
            first_person_forced || self.camera.mouse_locked() || self.user.rotation_type == 1;

        self.update_look(&input, first_person_forced);
        self.update_zoom(&input, frame.time);

        if movement_mode != MOVEMENT_SCRIPTABLE {
            self.update_movement(&frame, humanoid.as_ref(), movement_mode, &input);
        }
        if movement_mode != MOVEMENT_SCRIPTABLE && movement_mode != MOVEMENT_CLICK_TO_MOVE {
            self.update_jump(&frame, humanoid.as_ref(), &input);
        }
        let root_yaw = if camera_relative {
            Some(self.camera.yaw())
        } else {
            None
        };
        if let (Some(humanoid), Some(root)) = (humanoid.as_ref(), root.as_ref()) {
            frame.dom.without_event_observer(|| {
                let _ = humanoid.load_property(
                    "RotationType",
                    Variant::Enum(EnumValue(if camera_relative { 1 } else { 0 })),
                );
            });
            if let Some(yaw) = root_yaw {
                self.face_yaw(frame.dom, root, yaw);
            }
            frame
                .characters
                .borrow_mut()
                .record_intent_rotation(camera_relative, root_yaw);
        }

        let local_character = character.as_ref();
        self.camera.update(
            frame.dom,
            frame.physics,
            local_character,
            bounds,
            first_person_forced,
        );

        let player_characters = player_characters(frame.dom);
        self.animator.update(
            frame.dom,
            &player_characters,
            &mut frame.characters.borrow_mut(),
            frame.anim,
            frame.time,
            frame.dt,
        );

        self.previous_keys = input.keys.iter().copied().collect();
        self.previous_mouse = input.mouse_buttons.iter().copied().collect();
        self.previous_pad_buttons = input.pad_buttons();
    }

    /// Applies camera rotation from the mouse, arrows, sticks and touch.
    fn update_look(&mut self, input: &ControlSnapshot, forced_first_person: bool) {
        let mut yaw = 0.0;
        let mut pitch = 0.0;
        let mut rotated_by_pointer = false;

        if self.mouse_locked()
            || forced_first_person
            || input.mouse_buttons.contains(&UserInputType::MouseButton2)
        {
            let sensitivity = self.pointer_sensitivity();
            let inversion = if self.user.camera_y_inverted {
                -1.0
            } else {
                1.0
            };
            yaw += input.mouse_motion.x * sensitivity;
            pitch += input.mouse_motion.y * sensitivity * inversion;
            rotated_by_pointer = true;
        }

        if input.keys.contains(&KeyCode::Right) {
            yaw += self.config.look_rate * self.last_dt();
        }
        if input.keys.contains(&KeyCode::Left) {
            yaw -= self.config.look_rate * self.last_dt();
        }

        if let Some(pad) = input.pads.first()
            && let Some(stick) = pad.control(KeyCode::Thumbstick2)
        {
            yaw += stick.x * self.config.look_rate * self.last_dt();
            pitch += stick.y * self.config.look_rate * self.last_dt();
        }

        if !rotated_by_pointer {
            if let Some(touch) = self.camera_touch(input) {
                let current = touch.current;
                if let Some(previous) = self.camera_touch_last {
                    let sensitivity = self.pointer_sensitivity();
                    let inversion = if self.user.camera_y_inverted {
                        -1.0
                    } else {
                        1.0
                    };
                    yaw += (current.x - previous.x) * sensitivity;
                    pitch += (current.y - previous.y) * sensitivity * inversion;
                }
                self.camera_touch_last = Some(current);
            } else {
                self.camera_touch_last = None;
            }
        }
        if yaw != 0.0 || pitch != 0.0 {
            self.camera.look(yaw, pitch);
        }
    }

    /// Applies zoom from the wheel, keys, D-pad and pinch.
    fn update_zoom(&mut self, input: &ControlSnapshot, time: f64) {
        if input.wheel != 0.0 {
            self.camera.zoom(input.wheel);
        }
        let zoom_in = input.keys.contains(&KeyCode::I) && !self.previous_keys.contains(&KeyCode::I);
        let zoom_out =
            input.keys.contains(&KeyCode::O) && !self.previous_keys.contains(&KeyCode::O);
        if zoom_in {
            self.camera.zoom(-1.0);
        }
        if zoom_out {
            self.camera.zoom(1.0);
        }
        if let Some(pad) = input.pads.first() {
            let up = pad.held(KeyCode::DPadUp);
            let down = pad.held(KeyCode::DPadDown);
            let pressed = (up
                && !self
                    .previous_pad_buttons
                    .contains(&(pad.slot, KeyCode::DPadUp)))
                || (down
                    && !self
                        .previous_pad_buttons
                        .contains(&(pad.slot, KeyCode::DPadDown)));
            if (up || down) && (pressed || time >= self.zoom_repeat_at) {
                self.camera.zoom(if up { -1.0 } else { 1.0 });
                self.zoom_repeat_at = time + 1.0 / self.config.zoom_repeat_hz as f64;
            } else if !up && !down {
                self.zoom_repeat_at = f64::NEG_INFINITY;
            }
        }

        let touches: Vec<&TouchSnapshot> = input.touches.iter().collect();
        if touches.len() >= 2 {
            let span = (touches[1].current - touches[0].current).magnitude();
            if let Some((start_span, start_distance)) = self.pinch {
                if span > 1.0 {
                    self.camera.set_distance(start_distance * start_span / span);
                }
            } else {
                self.pinch = Some((span, self.camera.distance()));
            }
        } else {
            self.pinch = None;
        }
    }

    /// Applies movement input and the click-to-move mode.
    fn update_movement(
        &mut self,
        frame: &ControllerFrame<'_>,
        humanoid: Option<&Instance>,
        movement_mode: u32,
        input: &ControlSnapshot,
    ) {
        let Some(humanoid) = humanoid else {
            return;
        };
        if movement_mode == MOVEMENT_CLICK_TO_MOVE {
            let clicked = self.clicked_position(input);
            if let Some(position) = clicked
                && let Some(world) =
                    self.click_to_world(frame, position, humanoid, self.last_client_size)
            {
                let _ = frame.characters.borrow_mut().humanoid_move_to(
                    humanoid.referent(),
                    world,
                    None,
                );
            }
            return;
        }

        let (mut right, mut forward) = keyboard_axes(&input.keys);
        let touch_stick = touch_stick(&input.touches, self.last_client_size, &self.config);
        if let Some(stick) = touch_stick {
            right += stick.x;
            forward += stick.y;
        }
        if let Some(pad) = input.pads.first()
            && let Some(stick) = pad.control(KeyCode::Thumbstick1)
        {
            right += stick.x;
            forward += stick.y;
        }
        let (right, forward) = clamp_axes(right, forward);
        let (sin_yaw, cos_yaw) = self.camera.yaw().sin_cos();
        let right_axis = Vector3::new(cos_yaw, 0.0, -sin_yaw);
        let swimming =
            frame.characters.borrow().state_of(humanoid.referent()) == Some(state::SWIMMING);
        let direction = if swimming {
            // Swimming follows the camera's pitch as well as its yaw.
            let view = -self.camera.view_direction();
            right_axis * right + view * forward
        } else {
            let forward_axis = Vector3::new(-sin_yaw, 0.0, -cos_yaw);
            right_axis * right + forward_axis * forward
        };
        let _ = frame
            .characters
            .borrow_mut()
            .humanoid_move(humanoid.referent(), direction, false);
    }

    /// Applies the jump request, including the touch auto-jump rule.
    fn update_jump(
        &mut self,
        frame: &ControllerFrame<'_>,
        humanoid: Option<&Instance>,
        input: &ControlSnapshot,
    ) {
        let Some(humanoid) = humanoid else {
            return;
        };
        let referent = humanoid.referent();
        let mut jump = input.keys.contains(&KeyCode::Space);
        if let Some(pad) = input.pads.first() {
            jump |= pad.held(KeyCode::ButtonA);
        }
        let touch_jump = input.touches.iter().any(|touch| {
            touch.start.x >= self.last_client_size.x * self.config.touch_jump_width
                && touch.start.y >= self.last_client_size.y * self.config.touch_jump_height
        });
        jump |= touch_jump;

        let known_state = frame.characters.borrow().state_of(referent);
        if let Some(state_value) = known_state {
            if matches!(
                state_value,
                state::DEAD | state::PHYSICS | state::PLATFORM_STANDING
            ) {
                let _ = frame
                    .characters
                    .borrow_mut()
                    .humanoid_request_jump(referent, false);
                return;
            }
            if !frame
                .characters
                .borrow_mut()
                .humanoid_get_state_enabled(referent, JUMPING)
            {
                let _ = frame
                    .characters
                    .borrow_mut()
                    .humanoid_request_jump(referent, false);
                return;
            }
        }

        let touch_moving = touch_stick(&input.touches, self.last_client_size, &self.config)
            .is_some_and(|stick| stick.magnitude() > 0.05);
        if !jump
            && touch_moving
            && bool_property(humanoid, "AutoJumpEnabled", true)
            && known_state.is_some_and(|value| matches!(value, RUNNING | LANDED))
            && frame.time >= self.auto_jump_at
            && self.auto_jump_obstruction(frame, humanoid)
        {
            jump = true;
            self.auto_jump_at = frame.time + self.config.auto_jump_cooldown as f64;
        }
        let _ = frame
            .characters
            .borrow_mut()
            .humanoid_request_jump(referent, jump);
    }

    /// Tests for a forward obstacle a touch character should auto-jump.
    fn auto_jump_obstruction(&self, frame: &ControllerFrame<'_>, humanoid: &Instance) -> bool {
        let Some(model) = humanoid.parent() else {
            return false;
        };
        let Some(root) = character::find_root(&model) else {
            return false;
        };
        let Some(Variant::CFrame(root_frame)) = root.get_property("CFrame") else {
            return false;
        };
        let rig_type = enum_property(humanoid, "RigType").unwrap_or(0);
        let root_size = match root.get_property("Size") {
            Some(Variant::Vector3(size)) => size,
            _ => Vector3::new(2.0, 2.0, 1.0),
        };
        let hip_height = float_property(humanoid, "HipHeight").unwrap_or(0.0);
        let leg_length = if rig_type == 1 {
            0.0
        } else {
            character::find_part(&model, "Left Leg")
                .and_then(|leg| match leg.get_property("Size") {
                    Some(Variant::Vector3(size)) => Some(size.y),
                    _ => None,
                })
                .unwrap_or(2.0)
        };
        let height = character::root_height(rig_type, root_size.y, hip_height, leg_length);
        let floor_line = root_frame.position().y - height;
        let jump_height = float_property(humanoid, "JumpHeight")
            .unwrap_or(7.2)
            .clamp(0.0, 1000.0);
        let (sin_yaw, cos_yaw) = self.camera.yaw().sin_cos();
        let move_direction = Vector3::new(-sin_yaw, 0.0, -cos_yaw);
        let probe = root_frame.position()
            + move_direction * (root_size.x * 0.5 + self.config.auto_jump_probe);
        let origin = Vector3::new(probe.x, floor_line + jump_height + 1.0, probe.z);
        let filter = QueryFilter {
            exclude: vec![root.referent()],
            ..QueryFilter::default()
        };
        let Ok(Some(hit)) = frame.physics.borrow().raycast_current(
            origin,
            Vector3::new(0.0, -(jump_height + 2.0), 0.0),
            &filter,
        ) else {
            return false;
        };
        if hit.normal.y < 0.7 {
            return false;
        }
        let top = hit.position.y - floor_line;
        top > 0.5 && top <= jump_height
    }

    /// Raycasts a click or tap to a world point.
    fn click_to_world(
        &self,
        frame: &ControllerFrame<'_>,
        position: Vector2,
        humanoid: &Instance,
        client_size: Vector2,
    ) -> Option<Vector3> {
        if client_size.x <= 0.0 || client_size.y <= 0.0 {
            return None;
        }
        let workspace = character::workspace(frame.dom)?;
        let camera = match workspace.get_property("CurrentCamera") {
            Some(Variant::Ref(Some(referent))) => frame.dom.instance(referent)?,
            _ => return None,
        };
        let camera_frame = match camera.get_property("CFrame") {
            Some(Variant::CFrame(cframe)) => cframe,
            _ => return None,
        };
        let field_of_view = float_property(&camera, "FieldOfView")
            .unwrap_or(self.config.default_field_of_view)
            .to_radians();
        let aspect = client_size.x / client_size.y;
        let tan = (field_of_view * 0.5).tan();
        let ndc_x = (position.x / client_size.x) * 2.0 - 1.0;
        let ndc_y = 1.0 - (position.y / client_size.y) * 2.0;
        let direction = camera_frame.look_vector()
            + camera_frame.right_vector() * (ndc_x * tan * aspect)
            + camera_frame.up_vector() * (ndc_y * tan);
        let direction = if direction.magnitude() > 1.0e-6 {
            direction.unit()
        } else {
            return None;
        };
        let excluded = humanoid
            .parent()
            .map(|model| {
                model
                    .descendants()
                    .into_iter()
                    .filter(|part| part.is_a("BasePart"))
                    .map(|part| part.referent())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let filter = QueryFilter {
            exclude: excluded,
            ..QueryFilter::default()
        };
        let hit = frame
            .physics
            .borrow()
            .raycast_current(
                camera_frame.position(),
                direction * self.config.click_ray_length,
                &filter,
            )
            .ok()
            .flatten()?;
        Some(hit.position)
    }

    /// The screen position of this frame's click, if any.
    fn clicked_position(&self, input: &ControlSnapshot) -> Option<Vector2> {
        let pressed = input.mouse_buttons.contains(&UserInputType::MouseButton1)
            && !self.previous_mouse.contains(&UserInputType::MouseButton1);
        if pressed {
            return Some(input.mouse_position);
        }
        input.tap_world
    }

    /// The touch contact that rotates the camera, if any.
    fn camera_touch<'a>(&self, input: &'a ControlSnapshot) -> Option<&'a TouchSnapshot> {
        if input.touches.len() != 1 {
            return None;
        }
        let touch = &input.touches[0];
        if self.is_movement_touch(touch) || self.is_jump_touch(touch) {
            return None;
        }
        Some(touch)
    }

    fn is_movement_touch(&self, touch: &TouchSnapshot) -> bool {
        let size = self.last_client_size;
        touch.start.x <= size.x * self.config.touch_stick_width
            && touch.start.y >= size.y * self.config.touch_stick_height
    }

    fn is_jump_touch(&self, touch: &TouchSnapshot) -> bool {
        let size = self.last_client_size;
        touch.start.x >= size.x * self.config.touch_jump_width
            && touch.start.y >= size.y * self.config.touch_jump_height
    }

    /// Makes the local character face the camera yaw.
    fn face_yaw(&self, dom: &Dom, root: &Instance, yaw: f32) {
        let Some(Variant::CFrame(current)) = root.get_property("CFrame") else {
            return;
        };
        let current_yaw = {
            let look = current.look_vector();
            (-look.x).atan2(-look.z)
        };
        if (current_yaw - yaw).abs() < 1.0e-6 {
            return;
        }
        let frame = CFrame::from_orientation(0.0, yaw, 0.0) + current.position();
        dom.without_event_observer(|| {
            let _ = root.load_property("CFrame", Variant::CFrame(frame));
        });
    }

    fn mouse_locked(&self) -> bool {
        self.camera.mouse_locked()
    }

    /// The delta used by the rate-based look bindings.
    fn last_dt(&self) -> f32 {
        self.frame_dt
    }
}

fn keyboard_axes(keys: &[KeyCode]) -> (f32, f32) {
    let mut right = 0.0;
    let mut forward = 0.0;
    if keys.contains(&KeyCode::D) {
        right += 1.0;
    }
    if keys.contains(&KeyCode::A) {
        right -= 1.0;
    }
    if keys.contains(&KeyCode::W) || keys.contains(&KeyCode::Up) {
        forward += 1.0;
    }
    if keys.contains(&KeyCode::S) || keys.contains(&KeyCode::Down) {
        forward -= 1.0;
    }
    (right, forward)
}

fn clamp_axes(right: f32, forward: f32) -> (f32, f32) {
    let right = if right.is_finite() { right } else { 0.0 };
    let forward = if forward.is_finite() { forward } else { 0.0 };
    let magnitude = (right * right + forward * forward).sqrt();
    if magnitude > 1.0 {
        (right / magnitude, forward / magnitude)
    } else {
        (right, forward)
    }
}

/// Reads the movement touch's virtual stick vector.
fn touch_stick(
    touches: &[TouchSnapshot],
    client_size: Vector2,
    config: &ControlConfig,
) -> Option<Vector2> {
    let mut stick = None;
    for touch in touches {
        if touch.start.x <= client_size.x * config.touch_stick_width
            && touch.start.y >= client_size.y * config.touch_stick_height
        {
            let delta = touch.current - touch.start;
            if delta.magnitude() < config.touch_deadzone {
                stick = Some(Vector2::ZERO);
                continue;
            }
            let range = config.touch_range.max(1.0);
            stick = Some(Vector2::new(
                (delta.x / range).clamp(-1.0, 1.0),
                (-delta.y / range).clamp(-1.0, 1.0),
            ));
        }
    }
    stick
}

/// The character model of every `Player` in the tree.
fn player_characters(dom: &Dom) -> Vec<(Instance, Instance)> {
    let Ok(Some(players)) = dom.root().find_service("Players") else {
        return Vec::new();
    };
    let mut characters = Vec::new();
    let mut seen = HashSet::new();
    for player in players.children() {
        if !player.is_a("Player") {
            continue;
        }
        let Some(character) = character_ref(&player).and_then(|r| dom.instance(r)) else {
            continue;
        };
        let Some(humanoid) = character::find_humanoid(&character) else {
            continue;
        };
        if seen.insert(character.referent().get()) {
            characters.push((character, humanoid));
        }
    }
    characters
}

fn character_ref(player: &Instance) -> Option<Ref> {
    match player.get_property("Character") {
        Some(Variant::Ref(referent)) => referent,
        _ => None,
    }
}

fn bool_property(instance: &Instance, name: &str, fallback: bool) -> bool {
    match instance.get_property(name) {
        Some(Variant::Bool(value)) => value,
        _ => fallback,
    }
}

fn float_property(instance: &Instance, name: &str) -> Option<f32> {
    match instance.get_property(name) {
        Some(Variant::Float32(value)) => Some(value),
        Some(Variant::Float64(value)) => Some(value as f32),
        _ => None,
    }
}

fn enum_property(instance: &Instance, name: &str) -> Option<u32> {
    match instance.get_property(name) {
        Some(Variant::Enum(value)) => Some(value.0),
        _ => None,
    }
}
