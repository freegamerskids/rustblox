//! Tool equip and activation semantics shared by scripts and the host.
//!
//! `Humanoid:EquipTool`/`UnequipTools`, `Tool:Activate`/`Deactivate`, the
//! `Equipped`/`Unequipped` events raised when a tool enters or leaves a
//! character, and activation from the left mouse button or a tap. The module
//! stores no per-tool state beyond the equipped set in the host, so a script
//! that parents a tool directly (as the backpack CoreScript does) raises the
//! same events.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{AnyUserData, Lua};
use rbx_dom::{Event, EventArgs, Instance, SignalKind, SignalTarget};
use rbx_variant::Variant;

use crate::error::ScriptError;
use crate::host::{HostState, flush, is_a};
use crate::input::{InputEventView, InputObjectView};
use crate::instance_api::InstanceData;
use crate::signal_api;

/// The numeric `Enum.UserInputType.MouseButton1` value.
const MOUSE_BUTTON_1: u32 = 0;

/// Installs the tool member functions.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<&'static str, mlua::Function> = HashMap::new();
    methods.insert(
        "Activate",
        lua.create_function(|lua, this: AnyUserData| {
            let (tool, host) = instance_self(&this)?;
            require_class(&host, &tool, "Tool", "Activate")?;
            signal_api::fire_named(lua, &host, tool.referent(), "Activated", Vec::new())?;
            Ok(())
        })?,
    );
    methods.insert(
        "Deactivate",
        lua.create_function(|lua, this: AnyUserData| {
            let (tool, host) = instance_self(&this)?;
            require_class(&host, &tool, "Tool", "Deactivate")?;
            signal_api::fire_named(lua, &host, tool.referent(), "Deactivated", Vec::new())?;
            Ok(())
        })?,
    );
    methods.insert(
        "EquipTool",
        lua.create_function(|lua, (this, tool): (AnyUserData, AnyUserData)| {
            let (humanoid, host) = instance_self(&this)?;
            require_class(&host, &humanoid, "Humanoid", "EquipTool")?;
            let (tool, _) = instance_self(&tool)?;
            require_class(&host, &tool, "Tool", "EquipTool")?;
            Ok(equip_tool(lua, &host, &humanoid, &tool)?)
        })?,
    );
    methods.insert(
        "UnequipTools",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this)?;
            require_class(&host, &humanoid, "Humanoid", "UnequipTools")?;
            Ok(unequip_tools(lua, &host, &humanoid)?)
        })?,
    );
    host.borrow_mut().functions.tool_methods.extend(methods);
    Ok(())
}

/// The member function for a tool or humanoid method.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<mlua::Function> {
    let class = instance.class_name();
    let allowed = match class {
        "Tool" => matches!(key, "Activate" | "Deactivate"),
        _ => {
            let metadata = host.borrow().metadata.clone();
            is_a(metadata.as_ref(), class, "Humanoid")
                && matches!(key, "EquipTool" | "UnequipTools")
        }
    };
    if !allowed {
        return None;
    }
    host.borrow().functions.tool_methods.get(key).cloned()
}

/// Raises `Equipped`/`Unequipped` when a tool's ancestry changes.
pub(crate) fn dispatch_dom_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: &Event,
) -> Result<(), ScriptError> {
    if *event.signal().kind() != SignalKind::AncestryChanged {
        return Ok(());
    }
    let SignalTarget::Instance { referent, .. } = event.signal().target() else {
        return Ok(());
    };
    let EventArgs::Ancestry { child, parent } = event.args() else {
        return Ok(());
    };
    // Only the moved subtree's own `AncestryChanged` describes the move.
    if child != referent {
        return Ok(());
    }
    let Some(tool) = host.borrow().instance(*child) else {
        return Ok(());
    };
    if !tool.is_a("Tool") {
        return Ok(());
    }
    let character = parent
        .and_then(|parent| host.borrow().instance(parent))
        .filter(is_character);
    let equipped = host.borrow().equipped_tools.contains(&tool.referent());
    match (character, equipped) {
        (Some(character), false) => {
            host.borrow_mut().equipped_tools.insert(tool.referent());
            signal_api::fire_named(lua, host, tool.referent(), "Equipped", Vec::new())?;
            if host.borrow().kind == crate::ScriptContextKind::Server
                && let Some(humanoid) = character
                    .children()
                    .into_iter()
                    .find(|child| child.is_a("Humanoid"))
            {
                signal_api::fire_named(
                    lua,
                    host,
                    humanoid.referent(),
                    "ServerEquipTool",
                    Vec::new(),
                )?;
            }
        }
        (None, true) => {
            host.borrow_mut().equipped_tools.remove(&tool.referent());
            signal_api::fire_named(lua, host, tool.referent(), "Unequipped", Vec::new())?;
        }
        _ => {}
    }
    Ok(())
}

/// Fires `Activated`/`Deactivated` for the equipped tool on pointer input.
pub(crate) fn fire_input(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: &InputEventView,
) -> Result<(), ScriptError> {
    match event {
        InputEventView::InputBegan {
            input,
            game_processed_event,
        } if !*game_processed_event => {
            if is_activation_input(host, input) {
                fire_activation(lua, host, "Activated")?;
            }
        }
        InputEventView::InputEnded {
            input,
            game_processed_event,
        } if !*game_processed_event => {
            if is_activation_input(host, input) {
                fire_activation(lua, host, "Deactivated")?;
            }
        }
        InputEventView::TouchTap {
            game_processed_event,
            ..
        } if !*game_processed_event => {
            fire_activation(lua, host, "Activated")?;
            fire_activation(lua, host, "Deactivated")?;
        }
        _ => {}
    }
    Ok(())
}

fn fire_activation(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    name: &str,
) -> Result<(), ScriptError> {
    let Some(tool) = equipped_tool(host) else {
        return Ok(());
    };
    if !bool_property(host, &tool, "Enabled").unwrap_or(true)
        || bool_property(host, &tool, "ManualActivationOnly").unwrap_or(false)
    {
        return Ok(());
    }
    signal_api::fire_named(lua, host, tool.referent(), name, Vec::new())
}

fn equipped_tool(host: &Rc<RefCell<HostState>>) -> Option<Instance> {
    let reference = host
        .borrow()
        .network
        .as_ref()
        .and_then(|network| network.borrow().local_player())?;
    let player = host.borrow().instance(reference)?;
    let character = match player.get_property("Character") {
        Some(Variant::Ref(Some(reference))) => host.borrow().instance(reference)?,
        _ => return None,
    };
    character
        .children()
        .into_iter()
        .find(|child| child.is_a("Tool"))
}

fn equip_tool(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    humanoid: &Instance,
    tool: &Instance,
) -> Result<(), ScriptError> {
    let Some(character) = humanoid.parent() else {
        return Err(ScriptError::Lua(
            "EquipTool requires a Humanoid in a character".to_owned(),
        ));
    };
    if !is_character(&character) {
        return Err(ScriptError::Lua(
            "EquipTool requires a Humanoid in a character".to_owned(),
        ));
    }
    let player = find_player_for_character(host, &character);
    let backpack = player
        .as_ref()
        .and_then(|player| player.find_first_child("Backpack", false));
    for child in character.children() {
        if child.is_a("Tool") && child.referent() != tool.referent() {
            let _ = child.set_parent(backpack.as_ref());
        }
    }
    if tool.parent().map(|parent| parent.referent()) != Some(character.referent()) {
        tool.set_parent(Some(&character))?;
    }
    flush(lua, host)?;
    Ok(())
}

fn unequip_tools(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    humanoid: &Instance,
) -> Result<(), ScriptError> {
    let Some(character) = humanoid.parent() else {
        return Ok(());
    };
    let player = find_player_for_character(host, &character);
    let backpack = player
        .as_ref()
        .and_then(|player| player.find_first_child("Backpack", false));
    for child in character.children() {
        if child.is_a("Tool") {
            let _ = child.set_parent(backpack.as_ref());
        }
    }
    flush(lua, host)?;
    Ok(())
}

fn find_player_for_character(
    host: &Rc<RefCell<HostState>>,
    character: &Instance,
) -> Option<Instance> {
    let players = host
        .borrow()
        .data_model
        .find_service("Players")
        .ok()
        .flatten()?;
    players.children().into_iter().find(|player| {
        matches!(
            player.get_property("Character"),
            Some(Variant::Ref(Some(reference))) if reference == character.referent()
        )
    })
}

fn is_character(instance: &Instance) -> bool {
    instance.is_a("Model")
        && instance
            .children()
            .into_iter()
            .any(|child| child.is_a("Humanoid"))
}

fn is_activation_input(host: &Rc<RefCell<HostState>>, input: &Rc<dyn InputObjectView>) -> bool {
    if input.user_input_type() == MOUSE_BUTTON_1 {
        return true;
    }
    let binding = (input.user_input_type(), input.key_code());
    host.borrow().activation_bindings.contains(&binding)
}

fn require_class(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    class: &str,
    member: &str,
) -> Result<(), ScriptError> {
    let metadata = host.borrow().metadata.clone();
    if is_a(metadata.as_ref(), instance.class_name(), class) {
        return Ok(());
    }
    Err(ScriptError::Lua(format!("{member} expects a {class}")))
}

fn bool_property(host: &Rc<RefCell<HostState>>, instance: &Instance, name: &str) -> Option<bool> {
    let value = instance.get_property(name).or_else(|| {
        host.borrow()
            .metadata
            .default_property(instance.class_name(), name)
    });
    match value {
        Some(Variant::Bool(value)) => Some(value),
        _ => None,
    }
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}
