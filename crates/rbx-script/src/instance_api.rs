//! The `Instance` userdata: property access, methods and signal lookup.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods, Value};
use rbx_variant::{EnumValue, ProtectedString, Variant, VariantType};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::enum_api::EnumItemData;
use crate::error::{IntoLuaResult, ScriptError};
use crate::host::{self, HostState, flush, is_a};
use crate::metadata::MemberSecurity;
use crate::signal_api::{self, HostSignal};

/// One `Instance` userdata.
#[derive(Clone)]
pub(crate) struct InstanceData {
    pub(crate) instance: rbx_dom::Instance,
    pub(crate) host: Rc<RefCell<HostState>>,
}

impl UserData for InstanceData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Instance");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = key_string(&key, "Instance")?;
            member_value(lua, this, &key)
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (Value, Value)| {
                let key = key_string(&key, "Instance")?;
                write_property(lua, &this.host, &this.instance, &key, value, true)
                    .map_err(mlua::Error::from)
            },
        );
        methods.add_meta_method(MetaMethod::ToString, |lua, this, ()| {
            let metatable = this
                .host
                .borrow()
                .instance_metatables
                .get(&this.instance.referent())
                .cloned();
            if let Some(metatable) = metatable
                && let Value::Function(function) = metatable.raw_get::<Value>("__tostring")?
            {
                let owner = instance_value(lua, &this.host, &this.instance)?;
                return function.call::<String>(Value::UserData(owner));
            }
            Ok(this.instance.get_full_name())
        });
    }
}

fn key_string(value: &Value, class: &str) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text
            .to_str()
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
            .to_string()),
        other => Err(mlua::Error::RuntimeError(format!(
            "attempt to index {class} with {}",
            other.type_name()
        ))),
    }
}

/// Returns the cached userdata for an instance.
pub(crate) fn instance_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
) -> Result<AnyUserData, ScriptError> {
    let referent = instance.referent();
    let cached = host.borrow().instance_objects.get(&referent).cloned();
    if let Some(cached) = cached {
        return Ok(cached);
    }
    let value = lua.create_userdata(InstanceData {
        instance: instance.clone(),
        host: Rc::clone(host),
    })?;
    if let Ok(mut state) = host.try_borrow_mut() {
        state.instance_objects.insert(referent, value.clone());
    }
    Ok(value)
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(rbx_dom::Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// Reads a script-visible member of an instance.
fn member_value(lua: &Lua, this: &InstanceData, key: &str) -> mlua::Result<Value> {
    let class = this.instance.class_name();
    check_member_security(&this.host, class, key, MemberAccess::Read)?;
    let property = crate::api::property_access(&this.host, class, key);
    if let Some(spec) = property
        && !spec.readable
    {
        return Err(unknown_member(class, key));
    }
    if let Some(value) = special_property(lua, this, key)? {
        return Ok(value);
    }
    if let Some(function) = crate::net::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::input::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::gui_api::member_function(lua, &this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) =
        crate::coregui_script::member_function(lua, &this.host, &this.instance, key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::badge_api::member_function(lua, &this.host, &this.instance, key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::camera_api::member_function(lua, &this.host, &this.instance, key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) =
        crate::world_api::member_function(&this.host, this.instance.class_name(), key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) =
        crate::spatial_api::member_function(&this.host, this.instance.class_name(), key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) =
        crate::anim_api::member_function(&this.host, this.instance.class_name(), key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::audio::member_function(lua, &this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::effects::member_function(lua, &this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::content::member_function(lua, &this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::style_api::member_function(lua, &this.host, &this.instance, key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) =
        crate::corescript_api::member_function(lua, &this.host, &this.instance, key)
    {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::textchat::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::tool_api::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::services_api::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::character_api::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::humanoid_api::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = crate::terrain_api::member_function(&this.host, &this.instance, key) {
        return Ok(Value::Function(function));
    }
    if let Some(function) = this
        .host
        .borrow()
        .functions
        .instance_methods
        .get(key)
        .cloned()
    {
        return Ok(Value::Function(function));
    }
    // A declared legacy spelling resolves to the canonical member, which owns
    // the behaviour and the access rules. Re-dispatching keeps one
    // implementation for both spellings and is what removes the placeholder
    // from the alias. The exact name keeps precedence: every dedicated case
    // above answered before this point.
    if let Some(canonical) = crate::api::canonical_member(&this.host, class, key)
        && canonical != key
    {
        return member_value(lua, this, canonical);
    }
    if let Some(value) =
        crate::api::generic_member_function(lua, &this.host, &this.instance, class, key)
            .map_err(mlua::Error::from)?
    {
        return Ok(value);
    }
    if let Some(signal) = instance_signal(this, key) {
        let signal = signal_api::signal_value(lua, &this.host, signal)?;
        return Ok(Value::UserData(signal));
    }
    if let Some(function) = this
        .host
        .borrow()
        .callback_values
        .get(&(this.instance.referent(), key.to_owned()))
        .cloned()
    {
        return Ok(Value::Function(function));
    }
    if let Some(value) = stored_property(lua, this, key)? {
        return Ok(value);
    }
    if let Some(spec) = property {
        return crate::api::default_property_value(lua, &this.host, class, key, spec)
            .map_err(mlua::Error::from);
    }
    if let Some(child) = this.instance.find_first_child(key, false) {
        return Ok(Value::UserData(instance_value(lua, &this.host, &child)?));
    }
    if let Some(value) = metatable_index(lua, this, key)? {
        return Ok(value);
    }
    Err(unknown_member(class, key))
}

/// Calls the per-instance `__index` metatable hook, when one is installed.
fn metatable_index(lua: &Lua, this: &InstanceData, key: &str) -> mlua::Result<Option<Value>> {
    let metatable = this
        .host
        .borrow()
        .instance_metatables
        .get(&this.instance.referent())
        .cloned();
    let Some(metatable) = metatable else {
        return Ok(None);
    };
    match metatable.raw_get::<Value>("__index")? {
        Value::Function(function) => {
            let owner = instance_value(lua, &this.host, &this.instance)?;
            let value = function.call::<Value>((Value::UserData(owner), key.to_owned()))?;
            // A custom `__index` answers the lookup; a nil result is the
            // member's value, exactly as in ordinary Lua table access.
            Ok(Some(value))
        }
        Value::Table(table) => Ok(Some(table.raw_get::<Value>(key)?)),
        _ => Ok(None),
    }
}

/// Calls the per-instance `__newindex` metatable hook for an unknown member.
fn metatable_newindex(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let metatable = host
        .borrow()
        .instance_metatables
        .get(&instance.referent())
        .cloned();
    let Some(metatable) = metatable else {
        return Ok(false);
    };
    match metatable.raw_get::<Value>("__newindex")? {
        Value::Function(function) => {
            let owner = instance_value(lua, host, instance)?;
            function.call::<()>((Value::UserData(owner), key.to_owned(), value.clone()))?;
            Ok(true)
        }
        Value::Table(table) => {
            table.raw_set(key, value.clone())?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Special-case properties the host owns rather than the tree.
fn special_property(lua: &Lua, this: &InstanceData, key: &str) -> mlua::Result<Option<Value>> {
    let instance = &this.instance;
    let host = &this.host;
    let class = instance.class_name();
    if crate::api::is_transform_alias(key) {
        let metadata = host.borrow().metadata.clone();
        if let Some(value) = crate::api::transform_property(metadata.as_ref(), instance, key) {
            let value = crate::api::property_value(lua, host, class, key, &value)?;
            return Ok(Some(value));
        }
    }
    if crate::api::is_font_alias(key) {
        let metadata = host.borrow().metadata.clone();
        if let Some(value) = crate::api::font_alias_property(metadata.as_ref(), instance, key) {
            let value = crate::api::property_value(lua, host, class, key, &value)?;
            return Ok(Some(value));
        }
    }
    if let Some(value) =
        crate::textchat::property(lua, host, instance, key).map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) =
        crate::net::special_property(lua, host, instance, key).map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) =
        crate::input::special_property(lua, host, instance, key).map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) =
        crate::gui_api::special_property(lua, host, instance, key).map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) = crate::coregui_script::special_property(lua, host, instance, key)
        .map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) = crate::camera_api::special_property(lua, host, instance, class, key)
        .map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) = crate::world_api::derived_property(lua, host, instance, class, key)
        .map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) =
        crate::spatial_api::special_property(lua, host, instance, key).map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if let Some(value) = crate::audio::property(lua, host, instance, key)? {
        return Ok(Some(value));
    }
    if let Some(value) = crate::content::property(lua, host, instance, key)? {
        return Ok(Some(value));
    }
    if let Some(value) =
        crate::terrain_api::special_property(lua, host, instance, key).map_err(mlua::Error::from)?
    {
        return Ok(Some(value));
    }
    if class == "DataModel" && key == "Workspace" {
        let workspace = host.borrow().workspace.clone();
        return Ok(Some(match workspace {
            Some(workspace) => Value::UserData(instance_value(lua, host, &workspace)?),
            None => Value::Nil,
        }));
    }
    if let Some(value) = crate::style_api::property(lua, host, instance, key)? {
        return Ok(Some(value));
    }
    if let Some(value) = crate::corescript_api::property(lua, host, instance, key)? {
        return Ok(Some(value));
    }
    if let Some(value) = crate::services_api::property(lua, host, instance, key)? {
        return Ok(Some(value));
    }
    if class == "Player" && key == "PlayerGui" {
        return Ok(Some(
            match instance.find_first_child_of_class("PlayerGui") {
                Some(player_gui) => Value::UserData(instance_value(lua, host, &player_gui)?),
                None => Value::Nil,
            },
        ));
    }
    if class == "Player" && key == "displayName" {
        let value = instance
            .get_property("DisplayName")
            .unwrap_or(Variant::String(String::new()));
        return Ok(Some(crate::api::property_value(
            lua,
            host,
            class,
            "DisplayName",
            &value,
        )?));
    }
    if class == "Player" && key == "Character" {
        let character = match instance.get_property("Character") {
            Some(Variant::Ref(Some(referent))) => host.borrow().instance(referent),
            _ => None,
        };
        return Ok(Some(match character {
            Some(character) => Value::UserData(instance_value(lua, host, &character)?),
            None => Value::Nil,
        }));
    }
    match key {
        "Name" | "name" => return Ok(Some(Value::String(lua.create_string(instance.name())?))),
        "Parent" | "parent" => {
            return Ok(Some(match instance.parent() {
                Some(parent) => Value::UserData(instance_value(lua, host, &parent)?),
                None => Value::Nil,
            }));
        }
        "ClassName" => return Ok(Some(Value::String(lua.create_string(class)?))),
        "Archivable" => {
            return Ok(Some(Value::Boolean(instance.archivable())));
        }
        "Enabled" | "Disabled" if is_a(host.borrow().metadata.as_ref(), class, "BaseScript") => {
            let enabled = host.borrow().script_enabled(instance.referent());
            let value = if key == "Enabled" { enabled } else { !enabled };
            return Ok(Some(Value::Boolean(value)));
        }
        "Source" => {
            let metadata = host.borrow().metadata.clone();
            if is_a(metadata.as_ref(), class, "LuaSourceContainer")
                && metadata.property_spec(class, "Source").is_some()
            {
                return Err(mlua::Error::RuntimeError(
                    "Source is not accessible from a game script".to_owned(),
                ));
            }
            return Ok(None);
        }
        "RunContext" => {
            let metadata = host.borrow().metadata.clone();
            let is_local = is_a(metadata.as_ref(), class, "LocalScript") || class == "LocalScript";
            let is_script = is_a(metadata.as_ref(), class, "Script") && !is_local;
            if !is_script && !is_local {
                return Ok(None);
            }
            let value = if is_local {
                0
            } else {
                host.borrow().run_context(instance)
            };
            let enum_name = host
                .borrow()
                .metadata
                .property_enum(class, "RunContext")
                .unwrap_or_else(|| "RunContext".to_owned());
            return Ok(Some(crate::api::enum_value_for(
                lua, host, &enum_name, value,
            )?));
        }
        _ => {}
    }
    Ok(None)
}

/// Which direction of a member a script is using.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberAccess {
    Read,
    Write,
}

/// Rejects a reflected member the current identity may not use.
fn check_member_security(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    member: &str,
    access: MemberAccess,
) -> Result<(), ScriptError> {
    let metadata = host.borrow().metadata.clone();
    let required = match access {
        MemberAccess::Read => metadata
            .property_security(class, member)
            .map(|(read, _)| read)
            .or_else(|| metadata.function_security(class, member))
            .or_else(|| metadata.event_security(class, member))
            .or_else(|| metadata.callback_security(class, member)),
        MemberAccess::Write => metadata
            .property_security(class, member)
            .map(|(_, write)| write)
            .or_else(|| metadata.callback_security(class, member)),
    };
    let Some(required) = required else {
        return Ok(());
    };
    let state = host.borrow();
    let allowed = match required {
        MemberSecurity::None => true,
        MemberSecurity::LocalUser | MemberSecurity::RobloxScript => state.is_core_script_current(),
        MemberSecurity::Plugin => state.kind == crate::ScriptContextKind::Plugin,
        MemberSecurity::RobloxEngine | MemberSecurity::NotAccessible => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(ScriptError::NotPermitted {
            class: class.to_owned(),
            member: member.to_owned(),
        })
    }
}

fn unknown_member(class: &str, member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("{member} is not a valid member of {class}"))
}

/// The named or DOM signal for an instance event member.
fn instance_signal(this: &InstanceData, key: &str) -> Option<HostSignal> {
    let instance = &this.instance;
    let signal = match key {
        "Changed" => HostSignal::Dom(instance.changed_signal()),
        "ChildAdded" => HostSignal::Dom(instance.child_added_signal()),
        "ChildRemoved" => HostSignal::Dom(instance.child_removed_signal()),
        "DescendantAdded" => HostSignal::Dom(instance.descendant_added_signal()),
        "DescendantRemoving" => HostSignal::Dom(instance.descendant_removing_signal()),
        "AncestryChanged" => HostSignal::Dom(instance.ancestry_changed_signal()),
        "AttributeChanged" => HostSignal::Dom(instance.attribute_changed_signal()),
        "Destroying" => HostSignal::Dom(instance.destroying_signal()),
        "PropertiesChanged" if instance.class_name() == "StyleRule" => HostSignal::Named {
            instance: instance.referent(),
            name: key.to_owned(),
        },
        // The style event exists on every instance but the reflected
        // declaration lives on `Instance`; answer it without a metadata walk.
        "StyledPropertiesChanged" => HostSignal::Named {
            instance: instance.referent(),
            name: key.to_owned(),
        },
        _ => {
            let class = instance.class_name();
            let metadata = this.host.borrow().metadata.clone();
            if !metadata.has_event(class, key) {
                return None;
            }
            HostSignal::Named {
                instance: instance.referent(),
                name: key.to_owned(),
            }
        }
    };
    Some(signal)
}

/// Reads a stored or declared-default property.
fn stored_property(lua: &Lua, this: &InstanceData, key: &str) -> mlua::Result<Option<Value>> {
    let instance = &this.instance;
    let class = instance.class_name();
    if key == "TextBounds" && matches!(class, "TextLabel" | "TextButton" | "TextBox") {
        let provider = this.host.borrow().text_bounds.clone();
        if let Some(provider) = provider
            && let Some(bounds) = provider.text_bounds(instance)
        {
            return Ok(Some(crate::api::property_value(
                lua,
                &this.host,
                class,
                key,
                &Variant::Vector2(bounds),
            )?));
        }
    }
    if let Some(value) = instance.get_property(key) {
        return Ok(Some(crate::api::property_value(
            lua, &this.host, class, key, &value,
        )?));
    }
    let metadata = this.host.borrow().metadata.clone();
    let Some(value) = metadata.default_property(class, key) else {
        return Ok(None);
    };
    Ok(Some(crate::api::property_value(
        lua, &this.host, class, key, &value,
    )?))
}

/// Writes a property, applying host-owned rules, then flushes occurrences.
///
/// `from_script` is false for host tooling, which may write `Source`.
pub(crate) fn write_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    name: &str,
    value: Value,
    from_script: bool,
) -> Result<(), ScriptError> {
    let class = instance.class_name();
    if from_script && class == "TextChatMessageProperties" {
        host.borrow_mut()
            .chat
            .written_properties
            .insert((instance.referent(), name.to_owned()));
    }
    if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() && matches!(value, Value::Function(_)) {
        eprintln!("[write-fn] {class}.{name} from_script={from_script}");
    }
    if from_script {
        check_member_security(host, class, name, MemberAccess::Write)?;
    }
    if class == "Player" && name == "PlayerGui" {
        return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
    }
    if crate::services_api::write_member(lua, host, instance, name, &value, from_script)? {
        return Ok(());
    }
    if crate::corescript_api::write_property(host, instance, name, &value)? {
        return Ok(());
    }
    if crate::textchat::write_property(lua, host, instance, class, name, &value)? {
        return Ok(());
    }
    if crate::net::write_member(lua, host, instance, name, &value)? {
        return Ok(());
    }
    if crate::audio::write_property(lua, host, instance, name, &value)? {
        return Ok(());
    }
    if crate::content::write_property(lua, host, instance, name, &value)? {
        return Ok(());
    }
    if crate::input::write_member(host, instance, name, &value)? {
        return Ok(());
    }
    if crate::gui_api::write_member(lua, host, instance, name, &value)? {
        return Ok(());
    }
    if crate::coregui_script::write_member(instance, name)? {
        return Ok(());
    }
    if crate::character_api::write_member(lua, host, instance, name, &value)? {
        return Ok(());
    }
    // A declared legacy spelling writes the canonical member and takes its
    // access rules. Every dedicated handler above keeps precedence, so a
    // lowercase spelling with its own implementation is untouched.
    if let Some(canonical) = crate::api::canonical_member(host, class, name)
        && canonical != name
    {
        return write_property(lua, host, instance, canonical, value, from_script);
    }
    if crate::terrain_api::write_property(instance, name) {
        return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
    }
    if crate::world_api::is_derived_property(host, class, name) {
        return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
    }
    match name {
        "Parent" => {
            let parent = match &value {
                Value::Nil => None,
                Value::UserData(userdata) if userdata.is::<InstanceData>() => {
                    let data = userdata.borrow::<InstanceData>()?;
                    Some(data.instance.clone())
                }
                _ => {
                    return Err(ScriptError::InvalidPropertyType {
                        property: name.to_owned(),
                        expected: "Instance or nil",
                    });
                }
            };
            {
                let state = host.borrow();
                if !state.is_core_script_current()
                    && (state.is_protected(instance)
                        || parent
                            .as_ref()
                            .is_some_and(|parent| state.is_protected(parent)))
                {
                    return Err(ScriptError::Lua(
                        "CoreGui is protected from place scripts".to_owned(),
                    ));
                }
            }
            instance.set_parent(parent.as_ref())?;
            flush(lua, host)?;
            Ok(())
        }
        "Name" | "name" => {
            let text = match &value {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                Value::Integer(value) => value.to_string(),
                Value::Number(value) => value.to_string(),
                _other => {
                    return Err(ScriptError::InvalidPropertyType {
                        property: "Name".to_owned(),
                        expected: "string",
                    });
                }
            };
            instance.set_name(&text)?;
            flush(lua, host)?;
            Ok(())
        }
        "ClassName" => Err(ScriptError::ReadOnlyProperty(name.to_owned())),
        "Source" => {
            let metadata = host.borrow().metadata.clone();
            if !is_a(metadata.as_ref(), class, "LuaSourceContainer")
                || metadata.property_spec(class, "Source").is_none()
            {
                return write_fallback(lua, host, instance, class, name, value);
            }
            if from_script {
                return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
            }
            let text = expect_string(&value, "Source")?;
            instance.set_property("Source", Variant::ProtectedString(ProtectedString(text)))?;
            flush(lua, host)?;
            Ok(())
        }
        "Enabled" | "Disabled" if is_a(host.borrow().metadata.as_ref(), class, "BaseScript") => {
            let written = match &value {
                Value::Boolean(value) => *value,
                _ => {
                    return Err(ScriptError::InvalidPropertyType {
                        property: name.to_owned(),
                        expected: "boolean",
                    });
                }
            };
            let enabled = if name == "Enabled" { written } else { !written };
            write_enabled(lua, host, instance, name, enabled)
        }
        "RunContext" => {
            let metadata = host.borrow().metadata.clone();
            let is_local = is_a(metadata.as_ref(), class, "LocalScript") || class == "LocalScript";
            let is_script = is_a(metadata.as_ref(), class, "Script") && !is_local;
            if !is_script && !is_local {
                return write_fallback(lua, host, instance, class, name, value);
            }
            write_run_context(lua, host, instance, class, name, &value)
        }
        _ => write_fallback(lua, host, instance, class, name, value),
    }
}

/// Writes a property through the reflection declaration, falling back to the
/// permissive stored-value path when the metadata fixture declares nothing.
fn write_fallback(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: Value,
) -> Result<(), ScriptError> {
    if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() && matches!(value, Value::Function(_)) {
        eprintln!("[fallback] {class}.{name}");
    }
    if crate::api::write_transform_property(lua, host, instance, class, name, &value)? {
        flush(lua, host)?;
        notify_written_part(lua, host, instance, class, "CFrame")?;
        return Ok(());
    }
    if crate::api::write_font_alias(lua, host, instance, class, name, &value)? {
        return Ok(());
    }
    if crate::api::write_callback(host, instance, class, name, &value)? {
        return Ok(());
    }
    if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() {
        let meta = host.borrow().metadata.clone();
        eprintln!(
            "[write] {class}.{name} callback={} function={} property={:?}",
            meta.has_callback(class, name),
            meta.has_function(class, name),
            meta.property_spec(class, name).is_some()
        );
    }
    if crate::api::write_property(lua, host, instance, class, name, &value)? {
        notify_written_part(lua, host, instance, class, name)?;
        return Ok(());
    }
    let expected = property_expected(host, instance, class, name);
    let metadata = host.borrow().metadata.clone();
    let known = instance.get_property(name).is_some()
        || metadata.default_property(class, name).is_some()
        || metadata.property_type(class, name).is_some();
    if !known {
        if let Value::Function(function) = &value {
            let core = host.borrow().is_core_script_current();
            let key = (instance.referent(), name.to_owned());
            host.borrow_mut()
                .callback_values
                .insert(key.clone(), function.clone());
            host.borrow_mut().callback_core_owners.insert(key, core);
            return Ok(());
        }
        if metatable_newindex(lua, host, instance, name, &value)? {
            return Ok(());
        }
        return Err(ScriptError::UnknownMember {
            class: class.to_owned(),
            member: name.to_owned(),
        });
    }
    let variant = match lua_to_variant(lua, host, &value, expected) {
        Ok(variant) => variant,
        Err(error) => {
            if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() {
                eprintln!(
                    "[write-fail] {class}.{name} value={} expected={expected:?}",
                    value.type_name()
                );
            }
            return Err(error);
        }
    };
    let variant = crate::terrain_api::clamp_property_write(class, name, variant)?;
    instance.set_property(name, variant)?;
    flush(lua, host)?;
    notify_written_part(lua, host, instance, class, name)?;
    Ok(())
}

/// Notifies the character system when a part's `CFrame` is written.
fn notify_written_part(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
) -> Result<(), ScriptError> {
    crate::textchat::on_service_property_changed(host, instance, name);
    crate::spatial_api::notify_property_written(host, instance, name);
    if name != "CFrame" {
        return Ok(());
    }
    let metadata = host.borrow().metadata.clone();
    let base_part = is_a(metadata.as_ref(), class, "BasePart") || class == "BasePart";
    if base_part {
        crate::character_api::notify_part_written(lua, host, instance.referent(), name)?;
    }
    Ok(())
}

/// Applies a property write issued by engine code rather than a script.
///
/// Tween channels and other host subsystems write through the tree directly.
/// A transform alias (`Position`, `Orientation`, `Rotation` on a
/// transform-bearing class) is redirected to the canonical `CFrame`, so the
/// renderer and the physics mirror observe the same single transform change a
/// script write produces.
pub(crate) fn write_engine_property(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    name: &str,
    value: &Variant,
) -> Result<(), ScriptError> {
    if crate::api::is_transform_alias(name) {
        let class = instance.class_name();
        let metadata = host.borrow().metadata.clone();
        if let Some(cframe) =
            crate::api::transform_cframe_write(metadata.as_ref(), instance, class, name, value)?
        {
            instance.set_property("CFrame", Variant::CFrame(cframe))?;
            return Ok(());
        }
    }
    instance.set_property(name, value.clone())?;
    Ok(())
}

/// The declared variant type of a property, used to convert a script value.
fn property_expected(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
) -> Option<VariantType> {
    if let Some(value) = instance.get_property(name) {
        return Some(value.ty());
    }
    let metadata = host.borrow().metadata.clone();
    metadata.property_type(class, name).or_else(|| {
        metadata
            .default_property(class, name)
            .map(|value| value.ty())
    })
}

fn write_enabled(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    written: &str,
    enabled: bool,
) -> Result<(), ScriptError> {
    let referent = instance.referent();
    let current = host.borrow().script_enabled(referent);
    if current == enabled {
        return Ok(());
    }
    // The tree keeps the serialized `Disabled` view. Its occurrence records
    // are replaced by the canonical alias order below, so the emission
    // observer is suspended for the write and the queued records discarded.
    let dom = Rc::clone(&host.borrow().dom);
    let written_result =
        dom.without_event_observer(|| instance.set_property("Disabled", Variant::Bool(!enabled)));
    dom.drain_events();
    written_result?;
    let thread = {
        let mut state = host.borrow_mut();
        let runtime = state.script_runtime(referent);
        runtime.enabled = enabled;
        runtime.epoch += 1;
        if enabled { None } else { runtime.thread.take() }
    };
    if let Some(thread) = thread {
        host::kill_thread(lua, host, thread)?;
    }
    let alias = if written == "Enabled" {
        "Disabled"
    } else {
        "Enabled"
    };
    let changed = Value::String(lua.create_string(written)?);
    signal_api::fire_dom_signal(lua, host, instance.changed_signal(), vec![changed])?;
    signal_api::fire_dom_signal(
        lua,
        host,
        instance.get_property_changed_signal(written),
        Vec::new(),
    )?;
    signal_api::fire_dom_signal(
        lua,
        host,
        instance.get_property_changed_signal(alias),
        Vec::new(),
    )?;
    if enabled {
        let mut state = host.borrow_mut();
        if state.booted {
            let epoch = state.script_runtime(referent).epoch;
            state.deferred.push_back(host::DeferredJob::StartScript {
                script: referent,
                epoch,
            });
        }
    }
    Ok(())
}

fn write_run_context(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Value,
) -> Result<(), ScriptError> {
    let metadata = host.borrow().metadata.clone();
    let is_local = is_a(metadata.as_ref(), class, "LocalScript") || class == "LocalScript";
    if is_local {
        let number = enum_number(value).unwrap_or(u32::MAX);
        if number != 0 {
            return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
        }
        return Ok(());
    }
    if !is_a(metadata.as_ref(), class, "Script") {
        return Err(ScriptError::UnknownMember {
            class: class.to_owned(),
            member: name.to_owned(),
        });
    }
    let number = enum_number(value).ok_or_else(|| ScriptError::InvalidPropertyType {
        property: name.to_owned(),
        expected: "RunContext",
    })?;
    if number > 3 {
        return Err(ScriptError::InvalidPropertyType {
            property: name.to_owned(),
            expected: "RunContext",
        });
    }
    let current = host.borrow().run_context(instance);
    if current == number {
        return Ok(());
    }
    instance.set_property(name, Variant::Enum(EnumValue(number)))?;
    flush(lua, host)?;
    let referent = instance.referent();
    let thread = {
        let mut state = host.borrow_mut();
        let runtime = state.script_runtime(referent);
        runtime.epoch += 1;
        runtime.thread.take()
    };
    if let Some(thread) = thread {
        host::kill_thread(lua, host, thread)?;
    }
    {
        let mut state = host.borrow_mut();
        if state.booted {
            let epoch = state.script_runtime(referent).epoch;
            state.deferred.push_back(host::DeferredJob::StartScript {
                script: referent,
                epoch,
            });
        }
    }
    Ok(())
}

fn enum_number(value: &Value) -> Option<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<EnumItemData>() => userdata
            .borrow::<EnumItemData>()
            .ok()
            .map(|item| item.value),
        Value::Integer(value) => Some((*value).max(0) as u32),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Some(*value as u32),
        _ => None,
    }
}

fn expect_string(value: &Value, member: &str) -> Result<String, ScriptError> {
    match value {
        Value::String(text) => Ok(text
            .to_str()
            .map_err(|error| ScriptError::Lua(error.to_string()))?
            .to_string()),
        _ => Err(ScriptError::InvalidPropertyType {
            property: member.to_owned(),
            expected: "string",
        }),
    }
}

/// Cheaply deep-copies a table argument at a `BindableEvent` boundary.
pub(crate) fn boundary_copy(
    lua: &Lua,
    value: &Value,
    seen: &mut HashMap<usize, Table>,
    depth: u32,
) -> Result<Value, ScriptError> {
    if depth > 64 {
        return Err(ScriptError::UnsupportedValue(
            "table nesting is too deep".to_owned(),
        ));
    }
    match value {
        Value::Table(table) => {
            let pointer = table.to_pointer() as usize;
            if let Some(copy) = seen.get(&pointer) {
                return Ok(Value::Table(copy.clone()));
            }
            let copy = lua.create_table()?;
            seen.insert(pointer, copy.clone());
            for pair in table.clone().pairs::<Value, Value>() {
                let (key, item) = pair?;
                let key = boundary_copy(lua, &key, seen, depth + 1)?;
                let item = boundary_copy(lua, &item, seen, depth + 1)?;
                copy.raw_set(key, item)?;
            }
            Ok(Value::Table(copy))
        }
        Value::UserData(_) | Value::Function(_) | Value::Thread(_) => Ok(value.clone()),
        other => Ok(other.clone()),
    }
}

/// Installs instance member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    // `Instance` constructor table.
    let instance_new = lua.create_function(|lua, args: mlua::MultiValue| {
        let mut args = args.into_iter();
        let class = args.next().unwrap_or(Value::Nil);
        let parent = args.next();
        if args.next().is_some() {
            return Err(mlua::Error::RuntimeError(
                "Instance.new accepts at most two arguments".to_owned(),
            ));
        }
        let host = host_from_lua(lua)?;
        let class = class_string(&class)?;
        let parent = parent.as_ref().map(expect_instance).transpose()?;
        let instance = {
            let dom = Rc::clone(&host.borrow().dom);
            dom.new_instance_with_parent(&class, parent.as_ref())
                .lua()?
        };
        flush(lua, &host)?;
        Ok(Value::UserData(instance_value(lua, &host, &instance)?))
    })?;
    let from_existing = lua.create_function(|lua, args: mlua::MultiValue| {
        let mut args = args.into_iter();
        let existing = args.next().unwrap_or(Value::Nil);
        if args.next().is_some() {
            return Err(mlua::Error::RuntimeError(
                "Instance.fromExisting accepts one argument".to_owned(),
            ));
        }
        let existing = match existing {
            Value::UserData(userdata) if userdata.is::<InstanceData>() => userdata,
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "Instance.fromExisting expects an Instance, got {}",
                    other.type_name()
                )));
            }
        };
        let (instance, host) = instance_self(&existing)?;
        let copy = instance.copy_without_descendants().lua()?;
        Ok(Value::UserData(instance_value(lua, &host, &copy)?))
    })?;
    {
        let mut state = host.borrow_mut();
        state.functions.instance_new = Some(instance_new);
        state.functions.instance_from_existing = Some(from_existing);
    }

    macro_rules! method {
        ($state:ident, $name:literal, $function:expr) => {{
            let function = lua.create_function($function)?;
            $state.functions.instance_methods.insert($name, function);
        }};
    }
    let mut state = host.borrow_mut();
    method!(state, "FindFirstChild", |lua,
                                      (this, name, recursive): (
        AnyUserData,
        String,
        Option<bool>
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(
            match instance.find_first_child(&name, recursive.unwrap_or(false)) {
                Some(child) => Value::UserData(instance_value(lua, &host, &child)?),
                None => Value::Nil,
            },
        )
    });
    method!(state, "FindFirstChildOfClass", |lua,
                                             (this, class): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(match instance.find_first_child_of_class(&class) {
            Some(child) => Value::UserData(instance_value(lua, &host, &child)?),
            None => Value::Nil,
        })
    });
    method!(state, "FindFirstChildWhichIsA", |lua,
                                              (
        this,
        class,
        recursive,
    ): (
        AnyUserData,
        String,
        Option<bool>
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(
            match instance.find_first_child_which_is_a(&class, recursive.unwrap_or(false)) {
                Some(child) => Value::UserData(instance_value(lua, &host, &child)?),
                None => Value::Nil,
            },
        )
    });
    method!(state, "FindFirstAncestor", |lua,
                                         (this, name): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(match instance.find_first_ancestor(&name) {
            Some(child) => Value::UserData(instance_value(lua, &host, &child)?),
            None => Value::Nil,
        })
    });
    method!(state, "FindFirstAncestorOfClass", |lua,
                                                (this, class): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(match instance.find_first_ancestor_of_class(&class) {
            Some(child) => Value::UserData(instance_value(lua, &host, &child)?),
            None => Value::Nil,
        })
    });
    method!(state, "FindFirstAncestorWhichIsA", |lua,
                                                 (this, class): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(match instance.find_first_ancestor_which_is_a(&class) {
            Some(child) => Value::UserData(instance_value(lua, &host, &child)?),
            None => Value::Nil,
        })
    });
    method!(state, "GetChildren", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        let table = lua.create_table()?;
        for (index, child) in instance.children().iter().enumerate() {
            table.raw_set(
                index + 1,
                Value::UserData(instance_value(lua, &host, child)?),
            )?;
        }
        Ok(table)
    });
    method!(state, "GetDescendants", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        let table = lua.create_table()?;
        for (index, child) in instance.descendants().iter().enumerate() {
            table.raw_set(
                index + 1,
                Value::UserData(instance_value(lua, &host, child)?),
            )?;
        }
        Ok(table)
    });
    method!(state, "ClearAllChildren", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        {
            let state = host.borrow();
            if state.is_protected(&instance) && !state.is_core_script_current() {
                return Err(mlua::Error::RuntimeError(
                    "CoreGui is protected from place scripts".to_owned(),
                ));
            }
        }
        for child in instance.children() {
            child.destroy().lua()?;
        }
        flush(lua, &host)?;
        Ok(())
    });
    method!(state, "Destroy", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        {
            let state = host.borrow();
            if state.is_protected(&instance) && !state.is_core_script_current() {
                return Err(mlua::Error::RuntimeError(
                    "CoreGui is protected from place scripts".to_owned(),
                ));
            }
        }
        instance.destroy().lua()?;
        flush(lua, &host)?;
        Ok(())
    });
    method!(state, "Clone", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        Ok(match instance.clone_instance().lua()? {
            Some(copy) => Value::UserData(instance_value(lua, &host, &copy)?),
            None => Value::Nil,
        })
    });
    method!(state, "IsA", |_, (this, class): (AnyUserData, String)| {
        let (instance, _) = instance_self(&this)?;
        Ok(instance.is_a(&class))
    });
    method!(state, "IsDescendantOf", |_,
                                      (this, ancestor): (
        AnyUserData,
        AnyUserData
    )| {
        let (instance, _) = instance_self(&this)?;
        let (ancestor, _) = instance_self(&ancestor)?;
        Ok(instance.is_descendant_of(&ancestor))
    });
    method!(state, "IsAncestorOf", |_,
                                    (this, descendant): (
        AnyUserData,
        AnyUserData
    )| {
        let (instance, _) = instance_self(&this)?;
        let (descendant, _) = instance_self(&descendant)?;
        Ok(instance.is_ancestor_of(&descendant))
    });
    method!(state, "FindFirstDescendant", |_,
                                           (this, _name): (
        AnyUserData,
        String
    )| {
        let (_instance, _) = instance_self(&this)?;
        // The reference client disables this method; the class reference says
        // to use the recursive form of FindFirstChild instead.
        Err::<Value, _>(mlua::Error::RuntimeError(
            "FindFirstDescendant is not enabled".to_owned(),
        ))
    });
    method!(state, "GetActor", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        let mut node = Some(instance);
        while let Some(current) = node {
            if current.class_name() == "Actor" {
                return Ok(Value::UserData(instance_value(lua, &host, &current)?));
            }
            node = current.parent();
        }
        Ok(Value::Nil)
    });
    method!(state, "IsPropertyModified", |_,
                                          (this, name): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let class = instance.class_name();
        let metadata = host.borrow().metadata.clone();
        let Some(spec) = metadata.property_spec(class, &name) else {
            return Err(mlua::Error::RuntimeError(format!(
                "Invalid argument to IsPropertyModified(): Class {class} has no property named `{name}`"
            )));
        };
        if !spec.readable {
            return Err(mlua::Error::RuntimeError(format!(
                "Invalid argument to IsPropertyModified(): {class}.{name} is write-only"
            )));
        }
        if !spec.writable {
            return Err(mlua::Error::RuntimeError(format!(
                "Invalid argument to IsPropertyModified(): {class}.{name} is read-only"
            )));
        }
        let default = metadata.default_property(class, &name);
        let current = instance.get_property(&name);
        Ok(match (current, default) {
            (Some(current), Some(default)) => current != default,
            _ => false,
        })
    });
    method!(state, "QueryDescendants", |lua,
                                        (this, selector): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let selector = crate::selector::Selector::parse(&selector).map_err(|error| {
            mlua::Error::RuntimeError(format!("Instance:QueryDescendants: {error}"))
        })?;
        let descendants = instance.descendants();
        let matched = selector.filter(descendants.iter());
        let table = lua.create_table()?;
        for (index, child) in matched.iter().enumerate() {
            table.raw_set(
                index + 1,
                Value::UserData(instance_value(lua, &host, child)?),
            )?;
        }
        Ok(table)
    });
    method!(state, "Remove", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        {
            let state = host.borrow();
            if state.is_protected(&instance) && !state.is_core_script_current() {
                return Err(mlua::Error::RuntimeError(
                    "CoreGui is protected from place scripts".to_owned(),
                ));
            }
        }
        instance.set_parent(None).lua()?;
        flush(lua, &host)?;
        Ok(())
    });
    method!(state, "GetAttribute", |lua,
                                    (this, name): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        Ok(match instance.get_attribute(&name) {
            Some(value) => variant_to_lua(lua, &host, &value).map_err(mlua::Error::from)?,
            None => Value::Nil,
        })
    });
    method!(state, "SetAttribute", |lua,
                                    (this, name, value): (
        AnyUserData,
        String,
        Value
    )| {
        let (instance, host) = instance_self(&this)?;
        match value {
            Value::Nil => instance.remove_attribute(&name).lua()?,
            value => {
                let variant = lua_to_variant(lua, &host, &value, None)?;
                instance.set_attribute(&name, variant).lua()?;
            }
        }
        flush(lua, &host)?;
        Ok(())
    });
    method!(state, "GetAttributes", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        let table = lua.create_table()?;
        for (name, value) in instance.attributes() {
            table.raw_set(
                name,
                variant_to_lua(lua, &host, &value).map_err(mlua::Error::from)?,
            )?;
        }
        Ok(table)
    });
    method!(
        state,
        "AddTag",
        |lua, (this, tag): (AnyUserData, String)| {
            let (instance, host) = instance_self(&this)?;
            instance.add_tag(&tag).lua()?;
            flush(lua, &host)?;
            Ok(())
        }
    );
    method!(
        state,
        "RemoveTag",
        |lua, (this, tag): (AnyUserData, String)| {
            let (instance, host) = instance_self(&this)?;
            instance.remove_tag(&tag).lua()?;
            flush(lua, &host)?;
            Ok(())
        }
    );
    method!(state, "HasTag", |_, (this, tag): (AnyUserData, String)| {
        let (instance, _) = instance_self(&this)?;
        Ok(instance.has_tag(&tag))
    });
    method!(state, "GetTags", |lua, this: AnyUserData| {
        let (instance, _) = instance_self(&this)?;
        let table = lua.create_table()?;
        for (index, tag) in instance.tags().into_iter().enumerate() {
            table.raw_set(index + 1, lua.create_string(&tag)?)?;
        }
        Ok(table)
    });
    method!(state, "GetPropertyChangedSignal", |lua,
                                                (this, name): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let class = instance.class_name();
        let name = crate::api::canonical_member(&host, class, &name).unwrap_or(name.as_str());
        let signal = signal_api::signal_value(
            lua,
            &host,
            HostSignal::Dom(instance.get_property_changed_signal(name)),
        )?;
        Ok(Value::UserData(signal))
    });
    method!(state, "GetAttributeChangedSignal", |lua,
                                                 (this, name): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let signal = signal_api::signal_value(
            lua,
            &host,
            HostSignal::Dom(instance.get_attribute_changed_signal(&name)),
        )?;
        Ok(Value::UserData(signal))
    });
    method!(state, "GetFullName", |_, this: AnyUserData| {
        let (instance, _) = instance_self(&this)?;
        Ok(instance.get_full_name())
    });
    method!(state, "ResetPropertyToDefault", |lua,
                                              (this, name): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let class = instance.class_name();
        let name = crate::api::canonical_member(&host, class, &name).unwrap_or(name.as_str());
        let default = host.borrow().metadata.default_property(class, name);
        let Some(default) = default else {
            return Ok(Value::Nil);
        };
        let value = variant_to_lua(lua, &host, &default)?;
        write_property(lua, &host, &instance, name, value, false)?;
        Ok(Value::Nil)
    });
    method!(state, "GetService", |lua,
                                  (this, class): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        if instance.class_name() != "DataModel" {
            return Err(mlua::Error::RuntimeError(
                "GetService expects a DataModel".to_owned(),
            ));
        }
        if class == "CoreGui" && !host.borrow().is_core_script_current() {
            return Err(mlua::Error::RuntimeError(
                "CoreGui is not accessible from place scripts".to_owned(),
            ));
        }
        let service = instance.get_service(&class).lua()?;
        flush(lua, &host)?;
        if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() && class == "Workspace" {
            eprintln!(
                "[getservice] Workspace -> {:?}",
                service.as_ref().map(|service| service.get_full_name())
            );
        }
        match service {
            Some(service) => {
                crate::textchat::on_get_service(&host, &service);
                Ok(Value::UserData(instance_value(lua, &host, &service)?))
            }
            None => Err(mlua::Error::RuntimeError(format!(
                "{class} is not a valid service"
            ))),
        }
    });
    method!(state, "FindService", |lua,
                                   (this, class): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        if instance.class_name() != "DataModel" {
            return Err(mlua::Error::RuntimeError(
                "FindService expects a DataModel".to_owned(),
            ));
        }
        if class == "CoreGui" && !host.borrow().is_core_script_current() {
            return Ok(Value::Nil);
        }
        let service = instance.find_service(&class).lua()?;
        Ok(match service {
            Some(service) => Value::UserData(instance_value(lua, &host, &service)?),
            None => Value::Nil,
        })
    });
    method!(state, "Fire", |lua,
                            (this, args): (
        AnyUserData,
        mlua::MultiValue
    )| {
        let (instance, host) = instance_self(&this)?;
        let class = instance.class_name();
        if !is_a(host.borrow().metadata.as_ref(), class, "BindableEvent") {
            return Err(mlua::Error::RuntimeError(format!(
                "{class} has no Fire method"
            )));
        }
        let mut seen = HashMap::new();
        let mut captured = Vec::new();
        for value in args {
            captured.push(boundary_copy(lua, &value, &mut seen, 0)?);
        }
        signal_api::fire_named(lua, &host, instance.referent(), "Event", captured)?;
        Ok(())
    });
    let wait_for_child_begin = lua.create_function(
        |lua,
         (this, name, timeout, recursive): (
            AnyUserData,
            String,
            Option<f64>,
            Option<bool>,
        )| {
            let (instance, host) = instance_self(&this)?;
            let outcome = host::wait_for_child(
                &host,
                &instance,
                &name,
                recursive.unwrap_or(false),
                timeout,
            )
            .map_err(mlua::Error::from)?;
            let (kind, value) = match outcome {
                host::ChildWaitOutcome::Found(child) => (
                    "found",
                    Value::UserData(instance_value(lua, &host, &child)?),
                ),
                host::ChildWaitOutcome::TimedOut => ("timeout", Value::Nil),
                host::ChildWaitOutcome::Parked => ("parked", Value::Nil),
            };
            Ok((lua.create_string(kind)?, value))
        },
    )?;
    // Deprecated `Instance` aliases: the documentation defines each one as a
    // variant of a canonical member, so it answers with that member itself.
    for (alias, canonical) in [
        ("children", "GetChildren"),
        ("getChildren", "GetChildren"),
        ("clone", "Clone"),
        ("destroy", "Destroy"),
        ("findFirstChild", "FindFirstChild"),
        ("isDescendantOf", "IsDescendantOf"),
        ("isA", "IsA"),
    ] {
        let function = state
            .functions
            .instance_methods
            .get(canonical)
            .cloned()
            .expect("the canonical member is installed first");
        state.functions.instance_methods.insert(alias, function);
    }
    // `Remove`/`remove` clear the parent without locking the instance, which
    // is the documented difference from `Destroy`.
    method!(state, "Remove", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        {
            let state = host.borrow();
            if state.is_protected(&instance) && !state.is_core_script_current() {
                return Err(mlua::Error::RuntimeError(
                    "CoreGui is protected from place scripts".to_owned(),
                ));
            }
        }
        instance.set_parent(None).lua()?;
        flush(lua, &host)?;
        Ok(())
    });
    let remove = state
        .functions
        .instance_methods
        .get("Remove")
        .cloned()
        .expect("Remove was just installed");
    state.functions.instance_methods.insert("remove", remove);
    method!(state, "FindFirstDescendant", |_,
                                           (_this, _name): (
        AnyUserData,
        String
    )| {
        Err::<Value, _>(mlua::Error::RuntimeError(
            "FindFirstDescendant is disabled and cannot be used".to_owned(),
        ))
    });
    method!(state, "GetActor", |lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        let mut current = Some(instance);
        while let Some(node) = current {
            if node.class_name() == "Actor" {
                return Ok(Value::UserData(instance_value(lua, &host, &node)?));
            }
            current = node.parent();
        }
        Ok(Value::Nil)
    });
    method!(state, "IsPropertyModified", |_,
                                          (this, property): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let class = instance.class_name();
        let metadata = host.borrow().metadata.clone();
        if metadata.property_spec(class, &property).is_none() {
            return Err(mlua::Error::RuntimeError(format!(
                "{property} is not a valid member of {class}"
            )));
        }
        let stored = instance.get_property(&property);
        let modified = match stored {
            Some(value) => metadata
                .default_property(class, &property)
                .is_none_or(|default| value != default),
            None => false,
        };
        Ok(modified)
    });
    method!(state, "QueryDescendants", |lua,
                                        (this, selector): (
        AnyUserData,
        String
    )| {
        let (instance, host) = instance_self(&this)?;
        let matches = crate::query_selector::query(&host, &instance, &selector)
            .map_err(mlua::Error::RuntimeError)?;
        let table = lua.create_table()?;
        for (index, node) in matches.iter().enumerate() {
            table.raw_set(
                index + 1,
                Value::UserData(instance_value(lua, &host, node)?),
            )?;
        }
        Ok(table)
    });
    state.functions.wait_for_child_begin = Some(wait_for_child_begin);
    drop(state);
    install_metatable_globals(lua, host)?;
    crate::frame::install_run_service(lua, host)?;
    Ok(())
}

/// Replaces `getmetatable` and `setmetatable` so an instance's metatable is a
/// script-owned hook table.
///
/// The instance userdata keeps its Rust metatable for `__index`,
/// `__newindex` and `__tostring`; `getmetatable(instance)` returns a per-instance
/// table that scripts may mutate, and `setmetatable(instance, table)` replaces
/// it. `__index`, `__newindex` and `__tostring` entries in that table are
/// consulted after ordinary member lookup. Every other value keeps Luau's own
/// behaviour.
fn install_metatable_globals(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let globals = lua.globals();
    let raw_get: mlua::Function = globals.get("getmetatable")?;
    let raw_set: mlua::Function = globals.get("setmetatable")?;
    let get_host = Rc::clone(host);
    let get = lua.create_function(move |lua, value: Value| {
        if let Value::UserData(userdata) = &value
            && userdata.is::<InstanceData>()
        {
            let referent = {
                let data = userdata.borrow::<InstanceData>()?;
                data.instance.referent()
            };
            if let Some(metatable) = get_host
                .borrow()
                .instance_metatables
                .get(&referent)
                .cloned()
            {
                return Ok(Value::Table(metatable));
            }
            let metatable = lua.create_table()?;
            metatable.set("__type", "Instance")?;
            get_host
                .borrow_mut()
                .instance_metatables
                .insert(referent, metatable.clone());
            return Ok(Value::Table(metatable));
        }
        raw_get.call::<Value>(value)
    })?;
    let set_host = Rc::clone(host);
    let set = lua.create_function(move |_, (value, metatable): (Value, Value)| {
        if let Value::UserData(userdata) = &value
            && userdata.is::<InstanceData>()
        {
            let referent = {
                let data = userdata.borrow::<InstanceData>()?;
                data.instance.referent()
            };
            match metatable {
                Value::Nil => {
                    set_host.borrow_mut().instance_metatables.remove(&referent);
                }
                Value::Table(table) => {
                    set_host
                        .borrow_mut()
                        .instance_metatables
                        .insert(referent, table);
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "setmetatable expects a table or nil, got {}",
                        other.type_name()
                    )));
                }
            }
            return Ok(value);
        }
        raw_set.call::<Value>((value, metatable))
    })?;
    globals.set("getmetatable", get)?;
    globals.set("setmetatable", set)?;
    Ok(())
}

pub(crate) fn host_from_lua(lua: &Lua) -> mlua::Result<Rc<RefCell<HostState>>> {
    lua.app_data_ref::<HostHandle>()
        .map(|handle| Rc::clone(&handle.0))
        .ok_or_else(|| mlua::Error::RuntimeError("script host is not installed".to_owned()))
}

/// Application data for closures that have no userdata receiver.
pub(crate) struct HostHandle(pub(crate) Rc<RefCell<HostState>>);

fn class_string(value: &Value) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text
            .to_str()
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
            .to_string()),
        other => Err(mlua::Error::RuntimeError(format!(
            "Instance.new expects a class name, got {}",
            other.type_name()
        ))),
    }
}

fn expect_instance(value: &Value) -> mlua::Result<rbx_dom::Instance> {
    match value {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            let data = userdata.borrow::<InstanceData>()?;
            Ok(data.instance.clone())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "expected an Instance, got {}",
            other.type_name()
        ))),
    }
}
