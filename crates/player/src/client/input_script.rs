//! Scripted input timelines for `player play --headless`.
//!
//! A timeline names events at a frame or a millisecond timestamp. The headless
//! runner translates each event through the same [`super::input`] adapter the
//! window loop uses, so a scripted key, text, pointer, wheel or focus event
//! reaches `UserInputService` and the GUI exactly as an operating-system event
//! would.
//!
//! Two formats are accepted, chosen by the first non-space byte:
//!
//! - text: one event per line, `<when> <event>`, where `<when>` is a bare frame
//!   number or a millisecond value with an `ms` suffix;
//! - JSON: an array (or `{"events": [...]}`) of objects with `frame` or `ms`
//!   plus an `event` kind.
//!
//! The full grammar is documented next to the module's parser and in
//! `docs/spec/client-app.md`.

use std::path::Path;

use serde_json::Value;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

/// When a scripted event happens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timestamp {
    /// A zero-based scheduler frame index.
    Frame(u64),
    /// A simulated time in milliseconds.
    Millis(f64),
}

impl Timestamp {
    /// Converts the timestamp to a zero-based frame index under a fixed
    /// timestep.
    ///
    /// Millisecond timestamps round to the nearest frame. A non-positive or
    /// non-finite `dt` maps every timestamp to frame zero rather than failing;
    /// callers validate the timestep first.
    pub fn frame_index(self, dt: f64) -> u64 {
        match self {
            Self::Frame(frame) => frame,
            Self::Millis(millis) => {
                if !dt.is_finite() || dt <= 0.0 {
                    return 0;
                }
                (millis / (dt * 1000.0)).round().max(0.0) as u64
            }
        }
    }
}

/// A key transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// The key goes down.
    Down,
    /// The key goes up.
    Up,
    /// The key goes down on its frame and up on the next frame.
    Press,
}

/// A mouse button transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonAction {
    /// The button goes down.
    Down,
    /// The button goes up.
    Up,
    /// The button goes down on its frame and up on the next frame.
    Click,
}

/// A request to change the engine mouse lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseLockAction {
    /// Lock the mouse.
    On,
    /// Unlock the mouse.
    Off,
    /// Flip the current state.
    Toggle,
}

/// One scripted input event.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEvent {
    /// A physical key transition.
    Key {
        /// The winit physical key.
        key: KeyCode,
        /// The transition.
        action: KeyAction,
        /// Whether this is an operating-system auto-repeat.
        repeat: bool,
    },
    /// Composed or IME text.
    Text(String),
    /// Absolute cursor motion in logical client pixels.
    MouseMove {
        /// X in client pixels.
        x: f32,
        /// Y in client pixels.
        y: f32,
    },
    /// A mouse button transition.
    MouseButton {
        /// The winit mouse button.
        button: MouseButton,
        /// The transition.
        action: ButtonAction,
    },
    /// A drag: press at the start, move in `steps` steps, release at the end.
    MouseDrag {
        /// Start position.
        from: (f32, f32),
        /// End position.
        to: (f32, f32),
        /// Number of interpolated motion frames; at least one.
        steps: u32,
    },
    /// Vertical wheel motion in notches; positive is away from the user.
    Wheel {
        /// Signed wheel notches.
        notches: f32,
    },
    /// A change to the engine mouse lock, delivered as the Shift transition
    /// the native and scripted controllers both use.
    MouseLock {
        /// The requested state.
        action: MouseLockAction,
    },
    /// A logical client-area resize in pixels.
    Resize {
        /// New width.
        width: u32,
        /// New height.
        height: u32,
    },
    /// A window focus change.
    Focus {
        /// True when the window gained focus.
        focused: bool,
    },
    /// A synchronization point; the runner captures it when
    /// `--capture-on-input-mark` is set.
    Mark {
        /// Mark name, used as the capture file stem.
        name: String,
    },
}

/// One event and its timestamp.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedEvent {
    /// When the event happens.
    pub at: Timestamp,
    /// What happens.
    pub event: ScriptEvent,
}

/// A parsed input timeline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputScript {
    events: Vec<TimedEvent>,
}

/// One event placed on the fixed-timestep frame grid.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledEvent {
    /// Zero-based frame index.
    pub frame: u64,
    /// The event delivered on that frame.
    pub event: ScriptEvent,
}

impl InputScript {
    /// Parses a timeline in text or JSON form.
    ///
    /// The format is chosen by the first non-whitespace byte: `[` or `{` is
    /// JSON, everything else is the line format.
    pub fn parse(source: &str) -> Result<Self, String> {
        let trimmed = source.trim_start();
        if trimmed.starts_with('[') || trimmed.starts_with('{') {
            Self::parse_json(source)
        } else {
            Self::parse_text(source)
        }
    }

    /// Reads and parses a timeline from a file.
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let source = std::fs::read_to_string(path)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        Self::parse(&source).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The parsed events in file order.
    #[cfg(test)]
    pub fn events(&self) -> &[TimedEvent] {
        &self.events
    }

    /// Places every event on the frame grid.
    ///
    /// `press` and `click` expand into a down event on their frame and an up
    /// event on the next frame, matching a real key or button held across a
    /// frame boundary. A drag expands into a press, interpolated motion frames
    /// and a release. The result is stable-sorted by frame; events sharing a
    /// frame keep their file order.
    pub fn schedule(&self, dt: f64) -> Vec<ScheduledEvent> {
        let mut scheduled = Vec::new();
        for timed in &self.events {
            let frame = timed.at.frame_index(dt);
            match &timed.event {
                ScriptEvent::Key {
                    key,
                    action: KeyAction::Press,
                    repeat,
                } => {
                    scheduled.push(ScheduledEvent {
                        frame,
                        event: ScriptEvent::Key {
                            key: *key,
                            action: KeyAction::Down,
                            repeat: *repeat,
                        },
                    });
                    scheduled.push(ScheduledEvent {
                        frame: frame.saturating_add(1),
                        event: ScriptEvent::Key {
                            key: *key,
                            action: KeyAction::Up,
                            repeat: false,
                        },
                    });
                }
                ScriptEvent::MouseButton {
                    button,
                    action: ButtonAction::Click,
                } => {
                    scheduled.push(ScheduledEvent {
                        frame,
                        event: ScriptEvent::MouseButton {
                            button: *button,
                            action: ButtonAction::Down,
                        },
                    });
                    scheduled.push(ScheduledEvent {
                        frame: frame.saturating_add(1),
                        event: ScriptEvent::MouseButton {
                            button: *button,
                            action: ButtonAction::Up,
                        },
                    });
                }
                ScriptEvent::MouseDrag { from, to, steps } => {
                    let steps = (*steps).max(1);
                    scheduled.push(ScheduledEvent {
                        frame,
                        event: ScriptEvent::MouseMove {
                            x: from.0,
                            y: from.1,
                        },
                    });
                    scheduled.push(ScheduledEvent {
                        frame,
                        event: ScriptEvent::MouseButton {
                            button: MouseButton::Left,
                            action: ButtonAction::Down,
                        },
                    });
                    for step in 1..=steps {
                        let t = step as f32 / steps as f32;
                        scheduled.push(ScheduledEvent {
                            frame: frame.saturating_add(u64::from(step)),
                            event: ScriptEvent::MouseMove {
                                x: from.0 + (to.0 - from.0) * t,
                                y: from.1 + (to.1 - from.1) * t,
                            },
                        });
                    }
                    scheduled.push(ScheduledEvent {
                        frame: frame.saturating_add(u64::from(steps)),
                        event: ScriptEvent::MouseButton {
                            button: MouseButton::Left,
                            action: ButtonAction::Up,
                        },
                    });
                }
                other => scheduled.push(ScheduledEvent {
                    frame,
                    event: other.clone(),
                }),
            }
        }
        scheduled.sort_by_key(|event| event.frame);
        scheduled
    }

    fn parse_text(source: &str) -> Result<Self, String> {
        let mut events = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (when, rest) = split_first_token(line)
                .ok_or_else(|| format!("line {}: expected <when> <event>", index + 1))?;
            let at =
                parse_timestamp(when).map_err(|error| format!("line {}: {error}", index + 1))?;
            let event =
                parse_text_event(rest).map_err(|error| format!("line {}: {error}", index + 1))?;
            events.push(TimedEvent { at, event });
        }
        Ok(Self { events })
    }

    fn parse_json(source: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(source)
            .map_err(|error| format!("invalid JSON input script: {error}"))?;
        let array = match value {
            Value::Array(array) => array,
            Value::Object(mut object) => object
                .remove("events")
                .and_then(|events| events.as_array().cloned())
                .ok_or_else(|| {
                    "a JSON input script must be an array or an object with an `events` array"
                        .to_owned()
                })?,
            _ => {
                return Err(
                    "a JSON input script must be an array or an object with an `events` array"
                        .to_owned(),
                );
            }
        };
        let mut events = Vec::with_capacity(array.len());
        for (index, value) in array.iter().enumerate() {
            let object = value
                .as_object()
                .ok_or_else(|| format!("event {}: expected an object", index + 1))?;
            let at = parse_json_timestamp(object)
                .map_err(|error| format!("event {}: {error}", index + 1))?;
            let event = parse_json_event(object)
                .map_err(|error| format!("event {}: {error}", index + 1))?;
            events.push(TimedEvent { at, event });
        }
        Ok(Self { events })
    }
}

/// Splits the first whitespace-separated token from the rest of the line.
fn split_first_token(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    match text.find(char::is_whitespace) {
        Some(index) => Some((&text[..index], text[index..].trim_start())),
        None => Some((text, "")),
    }
}

/// Parses a text-format timestamp.
fn parse_timestamp(token: &str) -> Result<Timestamp, String> {
    if let Some(millis) = token.strip_suffix("ms") {
        let value = millis
            .parse::<f64>()
            .map_err(|_| format!("`{token}` is not a millisecond timestamp"))?;
        if !value.is_finite() || value < 0.0 {
            return Err(format!("`{token}` is not a finite non-negative timestamp"));
        }
        Ok(Timestamp::Millis(value))
    } else {
        let frame = token
            .parse::<u64>()
            .map_err(|_| format!("`{token}` is not a frame or `ms` timestamp"))?;
        Ok(Timestamp::Frame(frame))
    }
}

/// Parses the event after a text-format timestamp.
fn parse_text_event(text: &str) -> Result<ScriptEvent, String> {
    let (verb, rest) = split_first_token(text).ok_or_else(|| "missing event".to_owned())?;
    match verb {
        "key" => {
            let mut tokens = rest.split_whitespace();
            let name = tokens
                .next()
                .ok_or_else(|| "expected `key <Name> [down|up|press]`".to_owned())?;
            let key = key_code(name)
                .ok_or_else(|| format!("`{name}` is not a winit physical key name"))?;
            let action = match tokens.next() {
                None => KeyAction::Press,
                Some("down") => KeyAction::Down,
                Some("up") => KeyAction::Up,
                Some("press") => KeyAction::Press,
                Some(other) => {
                    return Err(format!("key action `{other}` is not down, up or press"));
                }
            };
            if tokens.next().is_some() {
                return Err("expected `key <Name> [down|up|press]`".to_owned());
            }
            Ok(ScriptEvent::Key {
                key,
                action,
                repeat: false,
            })
        }
        "text" => Ok(ScriptEvent::Text(parse_text_value(rest)?)),
        "mouse" => parse_mouse_event(rest),
        "wheel" => Ok(ScriptEvent::Wheel {
            notches: parse_f32(rest.trim(), "wheel notches")?,
        }),
        "mouselock" => {
            let action = match rest.trim() {
                "" | "toggle" => MouseLockAction::Toggle,
                "on" => MouseLockAction::On,
                "off" => MouseLockAction::Off,
                other => {
                    return Err(format!(
                        "mouselock expects on, off or toggle, got `{other}`"
                    ));
                }
            };
            Ok(ScriptEvent::MouseLock { action })
        }
        "resize" => {
            let mut tokens = rest.split_whitespace();
            let width = parse_dimension(tokens.next(), "resize width")?;
            let height = parse_dimension(tokens.next(), "resize height")?;
            if tokens.next().is_some() {
                return Err("expected `resize <width> <height>`".to_owned());
            }
            Ok(ScriptEvent::Resize { width, height })
        }
        "focus" => {
            let focused = parse_bool(rest.trim(), "focus")?;
            Ok(ScriptEvent::Focus { focused })
        }
        "mark" => {
            let name = rest.trim();
            if name.is_empty() {
                return Err("mark expects a name".to_owned());
            }
            Ok(ScriptEvent::Mark {
                name: name.to_owned(),
            })
        }
        other => Err(format!("unknown event `{other}`")),
    }
}

fn parse_mouse_event(text: &str) -> Result<ScriptEvent, String> {
    let (kind, rest) = split_first_token(text)
        .ok_or_else(|| "expected `mouse move|drag|left|right|middle ...`".to_owned())?;
    match kind {
        "move" => {
            let mut tokens = rest.split_whitespace();
            let x = parse_f32_token(tokens.next(), "mouse x")?;
            let y = parse_f32_token(tokens.next(), "mouse y")?;
            if tokens.next().is_some() {
                return Err("expected `mouse move <x> <y>`".to_owned());
            }
            Ok(ScriptEvent::MouseMove { x, y })
        }
        "drag" => {
            let mut tokens = rest.split_whitespace();
            let from = (
                parse_f32_token(tokens.next(), "drag x0")?,
                parse_f32_token(tokens.next(), "drag y0")?,
            );
            let to = (
                parse_f32_token(tokens.next(), "drag x1")?,
                parse_f32_token(tokens.next(), "drag y1")?,
            );
            let steps = match tokens.next() {
                Some(value) => value
                    .parse::<u32>()
                    .map_err(|_| format!("drag steps `{value}` is not an integer"))?
                    .max(1),
                None => 4,
            };
            if tokens.next().is_some() {
                return Err("expected `mouse drag <x0> <y0> <x1> <y1> [steps]`".to_owned());
            }
            Ok(ScriptEvent::MouseDrag { from, to, steps })
        }
        "left" | "right" | "middle" => {
            let button = match kind {
                "left" => MouseButton::Left,
                "right" => MouseButton::Right,
                _ => MouseButton::Middle,
            };
            let action = match rest.trim() {
                "" | "click" => ButtonAction::Click,
                "down" => ButtonAction::Down,
                "up" => ButtonAction::Up,
                other => {
                    return Err(format!(
                        "mouse {kind} action `{other}` is not down, up or click"
                    ));
                }
            };
            Ok(ScriptEvent::MouseButton { button, action })
        }
        other => Err(format!("unknown mouse event `{other}`")),
    }
}

/// Parses a text value: the rest of the line, or a JSON string literal.
fn parse_text_value(text: &str) -> Result<String, String> {
    let text = text.trim_start();
    if text.starts_with('"') {
        serde_json::from_str::<String>(text)
            .map_err(|error| format!("invalid quoted text: {error}"))
    } else {
        Ok(text.to_owned())
    }
}

fn parse_timestamp_number(value: Option<&Value>, field: &str) -> Result<f64, String> {
    let value = value.ok_or_else(|| format!("missing `{field}`"))?;
    value
        .as_f64()
        .ok_or_else(|| format!("`{field}` expects a number"))
}

fn parse_json_timestamp(object: &serde_json::Map<String, Value>) -> Result<Timestamp, String> {
    let frame = object.get("frame");
    let millis = object.get("ms");
    match (frame, millis) {
        (Some(_), Some(_)) => Err("give exactly one of `frame` or `ms`".to_owned()),
        (Some(value), None) => {
            let frame = value
                .as_u64()
                .ok_or_else(|| "`frame` expects a non-negative integer".to_owned())?;
            Ok(Timestamp::Frame(frame))
        }
        (None, Some(value)) => {
            let millis = value
                .as_f64()
                .ok_or_else(|| "`ms` expects a number".to_owned())?;
            if !millis.is_finite() || millis < 0.0 {
                return Err("`ms` expects a finite non-negative number".to_owned());
            }
            Ok(Timestamp::Millis(millis))
        }
        (None, None) => Err("missing `frame` or `ms` timestamp".to_owned()),
    }
}

fn json_string(object: &serde_json::Map<String, Value>, field: &str) -> Result<String, String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing string `{field}`"))
}

fn json_f32(object: &serde_json::Map<String, Value>, field: &str) -> Result<f32, String> {
    let value = parse_timestamp_number(object.get(field), field)?;
    if !value.is_finite() {
        return Err(format!("`{field}` expects a finite number"));
    }
    Ok(value as f32)
}

fn json_bool(
    object: &serde_json::Map<String, Value>,
    field: &str,
    default: bool,
) -> Result<bool, String> {
    match object.get(field) {
        None => Ok(default),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("`{field}` expects a boolean")),
    }
}

fn parse_json_event(object: &serde_json::Map<String, Value>) -> Result<ScriptEvent, String> {
    let kind = json_string(object, "event")?;
    match kind.as_str() {
        "key" => {
            let name = json_string(object, "key")?;
            let key = key_code(&name)
                .ok_or_else(|| format!("`{name}` is not a winit physical key name"))?;
            let action = match object
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("press")
            {
                "down" => KeyAction::Down,
                "up" => KeyAction::Up,
                "press" => KeyAction::Press,
                other => {
                    return Err(format!("key state `{other}` is not down, up or press"));
                }
            };
            Ok(ScriptEvent::Key {
                key,
                action,
                repeat: json_bool(object, "repeat", false)?,
            })
        }
        "text" => Ok(ScriptEvent::Text(json_string(object, "text")?)),
        "mouse_move" => Ok(ScriptEvent::MouseMove {
            x: json_f32(object, "x")?,
            y: json_f32(object, "y")?,
        }),
        "mouse_button" => {
            let button = match json_string(object, "button")?.as_str() {
                "left" => MouseButton::Left,
                "right" => MouseButton::Right,
                "middle" => MouseButton::Middle,
                other => return Err(format!("unknown mouse button `{other}`")),
            };
            let action = match object
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("click")
            {
                "down" => ButtonAction::Down,
                "up" => ButtonAction::Up,
                "click" => ButtonAction::Click,
                other => {
                    return Err(format!(
                        "mouse button state `{other}` is not down, up or click"
                    ));
                }
            };
            Ok(ScriptEvent::MouseButton { button, action })
        }
        "mouse_drag" => Ok(ScriptEvent::MouseDrag {
            from: (json_f32(object, "x0")?, json_f32(object, "y0")?),
            to: (json_f32(object, "x1")?, json_f32(object, "y1")?),
            steps: object.get("steps").map_or(Ok(4), |value| {
                value
                    .as_u64()
                    .map(|steps| steps.max(1) as u32)
                    .ok_or_else(|| "`steps` expects a non-negative integer".to_owned())
            })?,
        }),
        "wheel" => Ok(ScriptEvent::Wheel {
            notches: json_f32(object, "notches")?,
        }),
        "mouselock" => {
            let action = match object
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("toggle")
            {
                "on" => MouseLockAction::On,
                "off" => MouseLockAction::Off,
                "toggle" => MouseLockAction::Toggle,
                other => {
                    return Err(format!(
                        "mouselock state `{other}` is not on, off or toggle"
                    ));
                }
            };
            Ok(ScriptEvent::MouseLock { action })
        }
        "resize" => {
            let width = object
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing non-negative integer `width`".to_owned())?;
            let height = object
                .get("height")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing non-negative integer `height`".to_owned())?;
            let width = dimension(width, "width")?;
            let height = dimension(height, "height")?;
            Ok(ScriptEvent::Resize { width, height })
        }
        "focus" => Ok(ScriptEvent::Focus {
            focused: json_bool(object, "focused", true)?,
        }),
        "mark" => Ok(ScriptEvent::Mark {
            name: json_string(object, "name")?,
        }),
        other => Err(format!("unknown event kind `{other}`")),
    }
}

fn parse_dimension(value: Option<&str>, field: &str) -> Result<u32, String> {
    let value = value.ok_or_else(|| format!("missing {field}"))?;
    let parsed = value
        .parse::<u32>()
        .map_err(|_| format!("{field} `{value}` is not an integer"))?;
    dimension(u64::from(parsed), field)
}

fn dimension(value: u64, field: &str) -> Result<u32, String> {
    let value = u32::try_from(value).map_err(|_| format!("{field} is too large"))?;
    if value == 0 {
        return Err(format!("{field} must be at least one"));
    }
    Ok(value)
}

fn parse_f32_token(value: Option<&str>, field: &str) -> Result<f32, String> {
    let value = value.ok_or_else(|| format!("missing {field}"))?;
    parse_f32(value, field)
}

fn parse_f32(value: &str, field: &str) -> Result<f32, String> {
    let parsed = value
        .parse::<f32>()
        .map_err(|_| format!("{field} `{value}` is not a number"))?;
    if !parsed.is_finite() {
        return Err(format!("{field} must be finite"));
    }
    Ok(parsed)
}

fn parse_bool(value: &str, field: &str) -> Result<bool, String> {
    match value {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        other => Err(format!(
            "{field} expects on/off or true/false, got `{other}`"
        )),
    }
}

/// Maps a winit `KeyCode` variant name to the key.
///
/// The names are the winit physical-key names (`docs/spec/input.md` uses the
/// same W3C positions). A few familiar aliases are accepted: `Return` for
/// `Enter`, `MetaLeft`/`MetaRight` for `SuperLeft`/`SuperRight`, and
/// `NumpadStar` for `NumpadMultiply`.
pub fn key_code(name: &str) -> Option<KeyCode> {
    use KeyCode as K;
    Some(match name {
        "Backquote" => K::Backquote,
        "Backslash" => K::Backslash,
        "BracketLeft" => K::BracketLeft,
        "BracketRight" => K::BracketRight,
        "Comma" => K::Comma,
        "Digit0" => K::Digit0,
        "Digit1" => K::Digit1,
        "Digit2" => K::Digit2,
        "Digit3" => K::Digit3,
        "Digit4" => K::Digit4,
        "Digit5" => K::Digit5,
        "Digit6" => K::Digit6,
        "Digit7" => K::Digit7,
        "Digit8" => K::Digit8,
        "Digit9" => K::Digit9,
        "Equal" => K::Equal,
        "IntlBackslash" => K::IntlBackslash,
        "IntlRo" => K::IntlRo,
        "IntlYen" => K::IntlYen,
        "KeyA" => K::KeyA,
        "KeyB" => K::KeyB,
        "KeyC" => K::KeyC,
        "KeyD" => K::KeyD,
        "KeyE" => K::KeyE,
        "KeyF" => K::KeyF,
        "KeyG" => K::KeyG,
        "KeyH" => K::KeyH,
        "KeyI" => K::KeyI,
        "KeyJ" => K::KeyJ,
        "KeyK" => K::KeyK,
        "KeyL" => K::KeyL,
        "KeyM" => K::KeyM,
        "KeyN" => K::KeyN,
        "KeyO" => K::KeyO,
        "KeyP" => K::KeyP,
        "KeyQ" => K::KeyQ,
        "KeyR" => K::KeyR,
        "KeyS" => K::KeyS,
        "KeyT" => K::KeyT,
        "KeyU" => K::KeyU,
        "KeyV" => K::KeyV,
        "KeyW" => K::KeyW,
        "KeyX" => K::KeyX,
        "KeyY" => K::KeyY,
        "KeyZ" => K::KeyZ,
        "Minus" => K::Minus,
        "Period" => K::Period,
        "Quote" => K::Quote,
        "Semicolon" => K::Semicolon,
        "Slash" => K::Slash,
        "AltLeft" => K::AltLeft,
        "AltRight" => K::AltRight,
        "Backspace" => K::Backspace,
        "CapsLock" => K::CapsLock,
        "ContextMenu" => K::ContextMenu,
        "ControlLeft" => K::ControlLeft,
        "ControlRight" => K::ControlRight,
        "Enter" | "Return" => K::Enter,
        "SuperLeft" | "MetaLeft" => K::SuperLeft,
        "SuperRight" | "MetaRight" => K::SuperRight,
        "ShiftLeft" => K::ShiftLeft,
        "ShiftRight" => K::ShiftRight,
        "Space" => K::Space,
        "Tab" => K::Tab,
        "Convert" => K::Convert,
        "KanaMode" => K::KanaMode,
        "Lang1" => K::Lang1,
        "Lang2" => K::Lang2,
        "Lang3" => K::Lang3,
        "Lang4" => K::Lang4,
        "Lang5" => K::Lang5,
        "NonConvert" => K::NonConvert,
        "Delete" => K::Delete,
        "End" => K::End,
        "Help" => K::Help,
        "Home" => K::Home,
        "Insert" => K::Insert,
        "PageDown" => K::PageDown,
        "PageUp" => K::PageUp,
        "ArrowDown" => K::ArrowDown,
        "ArrowLeft" => K::ArrowLeft,
        "ArrowRight" => K::ArrowRight,
        "ArrowUp" => K::ArrowUp,
        "NumLock" => K::NumLock,
        "Numpad0" => K::Numpad0,
        "Numpad1" => K::Numpad1,
        "Numpad2" => K::Numpad2,
        "Numpad3" => K::Numpad3,
        "Numpad4" => K::Numpad4,
        "Numpad5" => K::Numpad5,
        "Numpad6" => K::Numpad6,
        "Numpad7" => K::Numpad7,
        "Numpad8" => K::Numpad8,
        "Numpad9" => K::Numpad9,
        "NumpadAdd" => K::NumpadAdd,
        "NumpadBackspace" => K::NumpadBackspace,
        "NumpadClear" => K::NumpadClear,
        "NumpadClearEntry" => K::NumpadClearEntry,
        "NumpadComma" => K::NumpadComma,
        "NumpadDecimal" => K::NumpadDecimal,
        "NumpadDivide" => K::NumpadDivide,
        "NumpadEnter" => K::NumpadEnter,
        "NumpadEqual" => K::NumpadEqual,
        "NumpadHash" => K::NumpadHash,
        "NumpadMemoryAdd" => K::NumpadMemoryAdd,
        "NumpadMemoryClear" => K::NumpadMemoryClear,
        "NumpadMemoryRecall" => K::NumpadMemoryRecall,
        "NumpadMemoryStore" => K::NumpadMemoryStore,
        "NumpadMemorySubtract" => K::NumpadMemorySubtract,
        "NumpadMultiply" | "NumpadStar" => K::NumpadMultiply,
        "NumpadParenLeft" => K::NumpadParenLeft,
        "NumpadParenRight" => K::NumpadParenRight,
        "NumpadSubtract" => K::NumpadSubtract,
        "Escape" => K::Escape,
        "Fn" => K::Fn,
        "FnLock" => K::FnLock,
        "PrintScreen" => K::PrintScreen,
        "ScrollLock" => K::ScrollLock,
        "Pause" => K::Pause,
        "BrowserBack" => K::BrowserBack,
        "BrowserFavorites" => K::BrowserFavorites,
        "BrowserForward" => K::BrowserForward,
        "BrowserHome" => K::BrowserHome,
        "BrowserRefresh" => K::BrowserRefresh,
        "BrowserSearch" => K::BrowserSearch,
        "BrowserStop" => K::BrowserStop,
        "Eject" => K::Eject,
        "LaunchApp1" => K::LaunchApp1,
        "LaunchApp2" => K::LaunchApp2,
        "LaunchMail" => K::LaunchMail,
        "MediaPlayPause" => K::MediaPlayPause,
        "MediaSelect" => K::MediaSelect,
        "MediaStop" => K::MediaStop,
        "MediaTrackNext" => K::MediaTrackNext,
        "MediaTrackPrevious" => K::MediaTrackPrevious,
        "Power" => K::Power,
        "Sleep" => K::Sleep,
        "AudioVolumeDown" => K::AudioVolumeDown,
        "AudioVolumeMute" => K::AudioVolumeMute,
        "AudioVolumeUp" => K::AudioVolumeUp,
        "WakeUp" => K::WakeUp,
        "Meta" => K::Meta,
        "Hyper" => K::Hyper,
        "Turbo" => K::Turbo,
        "Abort" => K::Abort,
        "Resume" => K::Resume,
        "Suspend" => K::Suspend,
        "Again" => K::Again,
        "Copy" => K::Copy,
        "Cut" => K::Cut,
        "Find" => K::Find,
        "Open" => K::Open,
        "Paste" => K::Paste,
        "Props" => K::Props,
        "Select" => K::Select,
        "Undo" => K::Undo,
        "Hiragana" => K::Hiragana,
        "Katakana" => K::Katakana,
        "F1" => K::F1,
        "F2" => K::F2,
        "F3" => K::F3,
        "F4" => K::F4,
        "F5" => K::F5,
        "F6" => K::F6,
        "F7" => K::F7,
        "F8" => K::F8,
        "F9" => K::F9,
        "F10" => K::F10,
        "F11" => K::F11,
        "F12" => K::F12,
        "F13" => K::F13,
        "F14" => K::F14,
        "F15" => K::F15,
        "F16" => K::F16,
        "F17" => K::F17,
        "F18" => K::F18,
        "F19" => K::F19,
        "F20" => K::F20,
        "F21" => K::F21,
        "F22" => K::F22,
        "F23" => K::F23,
        "F24" => K::F24,
        "F25" => K::F25,
        "F26" => K::F26,
        "F27" => K::F27,
        "F28" => K::F28,
        "F29" => K::F29,
        "F30" => K::F30,
        "F31" => K::F31,
        "F32" => K::F32,
        "F33" => K::F33,
        "F34" => K::F34,
        "F35" => K::F35,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ButtonAction, InputScript, KeyAction, MouseLockAction, ScheduledEvent, ScriptEvent,
        Timestamp,
    };
    use winit::event::MouseButton;
    use winit::keyboard::KeyCode;

    #[test]
    fn a_text_timeline_parses_frames_and_milliseconds() {
        let script = InputScript::parse(
            "# comment\n\
             0 key Escape press\n\
             250ms key Tab down\n\
             500ms mouse move 100 200\n\
             750ms text \"hello world\"\n\
             1000ms mouse left down\n\
             1100ms wheel -1.5\n\
             1200ms mouselock on\n\
             1300ms resize 800 600\n\
             1400ms focus off\n\
             1500ms mark escape\n",
        )
        .expect("parse");
        assert_eq!(script.events().len(), 10);
        assert_eq!(script.events()[0].at, Timestamp::Frame(0));
        assert!(matches!(
            script.events()[0].event,
            ScriptEvent::Key {
                key: KeyCode::Escape,
                action: KeyAction::Press,
                ..
            }
        ));
        assert_eq!(script.events()[1].at, Timestamp::Millis(250.0));
        assert_eq!(
            script.events()[3].event,
            ScriptEvent::Text("hello world".to_owned())
        );
        assert_eq!(
            script.events()[5].event,
            ScriptEvent::Wheel { notches: -1.5 }
        );
        assert_eq!(
            script.events()[6].event,
            ScriptEvent::MouseLock {
                action: MouseLockAction::On
            }
        );
        assert_eq!(
            script.events()[7].event,
            ScriptEvent::Resize {
                width: 800,
                height: 600
            }
        );
        assert_eq!(
            script.events()[8].event,
            ScriptEvent::Focus { focused: false }
        );
        assert_eq!(
            script.events()[9].event,
            ScriptEvent::Mark {
                name: "escape".to_owned()
            }
        );
    }

    #[test]
    fn milliseconds_round_to_the_nearest_frame() {
        let script = InputScript::parse("500ms key Tab press\n29ms key Tab up\n").expect("parse");
        let scheduled = script.schedule(1.0 / 60.0);
        assert_eq!(scheduled[0].frame, 2);
        assert_eq!(scheduled[1].frame, 30);
        assert_eq!(scheduled[2].frame, 31);
        assert_eq!(
            Timestamp::Millis(500.0).frame_index(1.0 / 60.0),
            30,
            "500 ms is 30 frames at 60 Hz"
        );
        assert_eq!(Timestamp::Millis(1.0).frame_index(0.0), 0);
    }

    #[test]
    fn press_and_click_hold_across_a_frame_boundary() {
        let script = InputScript::parse("4 key Escape press\n4 mouse left click\n").expect("parse");
        let scheduled = script.schedule(1.0 / 60.0);
        assert_eq!(
            scheduled,
            vec![
                ScheduledEvent {
                    frame: 4,
                    event: ScriptEvent::Key {
                        key: KeyCode::Escape,
                        action: KeyAction::Down,
                        repeat: false
                    }
                },
                ScheduledEvent {
                    frame: 4,
                    event: ScriptEvent::MouseButton {
                        button: MouseButton::Left,
                        action: ButtonAction::Down
                    }
                },
                ScheduledEvent {
                    frame: 5,
                    event: ScriptEvent::Key {
                        key: KeyCode::Escape,
                        action: KeyAction::Up,
                        repeat: false
                    }
                },
                ScheduledEvent {
                    frame: 5,
                    event: ScriptEvent::MouseButton {
                        button: MouseButton::Left,
                        action: ButtonAction::Up
                    }
                },
            ]
        );
    }

    #[test]
    fn a_drag_expands_with_interpolated_motion() {
        let script = InputScript::parse("2 mouse drag 0 0 10 20 2\n").expect("parse");
        let scheduled = script.schedule(1.0 / 60.0);
        assert_eq!(scheduled.len(), 5);
        assert_eq!(scheduled[0].frame, 2);
        assert_eq!(
            scheduled[0].event,
            ScriptEvent::MouseMove { x: 0.0, y: 0.0 }
        );
        assert_eq!(
            scheduled[1].event,
            ScriptEvent::MouseButton {
                button: MouseButton::Left,
                action: ButtonAction::Down
            }
        );
        assert_eq!(scheduled[2].frame, 3);
        assert_eq!(
            scheduled[2].event,
            ScriptEvent::MouseMove { x: 5.0, y: 10.0 }
        );
        assert_eq!(scheduled[3].frame, 4);
        assert_eq!(
            scheduled[3].event,
            ScriptEvent::MouseMove { x: 10.0, y: 20.0 }
        );
        assert_eq!(
            scheduled[4].event,
            ScriptEvent::MouseButton {
                button: MouseButton::Left,
                action: ButtonAction::Up
            }
        );
    }

    #[test]
    fn a_json_timeline_matches_the_text_form() {
        let script = InputScript::parse(
            r#"[
                {"frame": 0, "event": "key", "key": "Escape", "state": "press"},
                {"ms": 250, "event": "mouse_button", "button": "right", "state": "click"},
                {"frame": 3, "event": "text", "text": "hi"},
                {"frame": 4, "event": "wheel", "notches": 2},
                {"frame": 5, "event": "focus", "focused": false},
                {"frame": 6, "event": "mouselock", "state": "off"},
                {"frame": 7, "event": "resize", "width": 320, "height": 200},
                {"frame": 8, "event": "mark", "name": "done"}
            ]"#,
        )
        .expect("parse");
        assert_eq!(script.events().len(), 8);
        assert_eq!(script.events()[0].at, Timestamp::Frame(0));
        assert_eq!(script.events()[1].at, Timestamp::Millis(250.0));
        assert_eq!(
            script.events()[1].event,
            ScriptEvent::MouseButton {
                button: MouseButton::Right,
                action: ButtonAction::Click
            }
        );
        assert_eq!(script.events()[2].event, ScriptEvent::Text("hi".to_owned()));
        assert_eq!(
            script.events()[5].event,
            ScriptEvent::MouseLock {
                action: MouseLockAction::Off
            }
        );
        assert_eq!(
            script.events()[7].event,
            ScriptEvent::Mark {
                name: "done".to_owned()
            }
        );
    }

    #[test]
    fn a_json_object_wrapper_is_accepted() {
        let script = InputScript::parse(r#"{"events":[{"frame":2,"event":"mark","name":"x"}]}"#)
            .expect("parse");
        assert_eq!(script.events().len(), 1);
    }

    #[test]
    fn malformed_timelines_are_rejected() {
        for source in [
            "0 key NotAKey press\n",
            "0 key Escape sideways\n",
            "0 mouse sideways 1 2\n",
            "0 resize 0 10\n",
            "0 wheel nope\n",
            "0 mark\n",
            "0 what\n",
            "soon key Escape press\n",
            "0 mouse move 1\n",
            "[{\"event\":\"mark\",\"name\":\"x\"}]",
            "[{\"frame\":0,\"ms\":1,\"event\":\"mark\",\"name\":\"x\"}]",
            "[{\"frame\":0,\"event\":\"key\",\"key\":\"NotAKey\"}]",
        ] {
            assert!(
                InputScript::parse(source).is_err(),
                "`{source}` should be rejected"
            );
        }
    }

    #[test]
    fn marks_and_comments_keep_their_order() {
        let script =
            InputScript::parse("# first\n0 mark one\n# second\n1 mark two\n").expect("parse");
        assert_eq!(
            script.events()[0].event,
            ScriptEvent::Mark {
                name: "one".to_owned()
            }
        );
        assert_eq!(
            script.events()[1].event,
            ScriptEvent::Mark {
                name: "two".to_owned()
            }
        );
    }
}
