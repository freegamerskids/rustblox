//! Script-visible UI styling classes.
//!
//! `StyleRule:SetProperties` and its siblings are ordinary public API: any
//! script, not only a core script, may author a style sheet. The property map
//! of a rule is persisted on the instance so the engine's renderer can read it
//! without a second channel: each entry becomes a reserved instance attribute
//! with the same `Variant` value. The reserved prefix is filtered out of the
//! ordinary `GetAttribute`/`GetAttributes` surface, so the style data is
//! engine-private. `docs/spec/gui-styles.md` records the behaviour.
//!
//! `StyleSheet:SetDerives`, `StyleBase:InsertStyleRule` and the `StyleQuery`
//! condition methods are implemented here as well because they create or
//! mutate instance-tree state rather than rendering state.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;
use rbx_variant::{EnumValue, FontStyle, Variant};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::error::ScriptError;
use crate::host::{HostState, flush};
use crate::instance_api::{InstanceData, instance_value};

/// The serialized `StyleRule.PropertiesSerialize` map magic and version.
const PROPERTY_MAP_MAGIC: &[u8; 4] = b"RBXS";
const PROPERTY_MAP_VERSION: u8 = 1;

/// Encodes a style rule's property map for `PropertiesSerialize`.
///
/// The format is private to the engine: a magic, a version, the entry count
/// and, per entry, a name and a tagged value. The style renderer decodes it
/// through [`decode_rule_properties`].
pub fn encode_rule_properties(
    properties: &BTreeMap<String, Variant>,
) -> Result<Vec<u8>, ScriptError> {
    let mut out = Vec::with_capacity(16 + properties.len() * 16);
    out.extend_from_slice(PROPERTY_MAP_MAGIC);
    out.push(PROPERTY_MAP_VERSION);
    out.extend_from_slice(&(properties.len() as u32).to_le_bytes());
    for (name, value) in properties {
        write_string(&mut out, name);
        encode_value(&mut out, value)?;
    }
    Ok(out)
}

/// Decodes a style rule's property map.
pub fn decode_rule_properties(bytes: &[u8]) -> BTreeMap<String, Variant> {
    let mut decoder = Decoder { bytes, position: 0 };
    let mut properties = BTreeMap::new();
    if decoder.take(4) != Some(PROPERTY_MAP_MAGIC) {
        return properties;
    }
    if decoder.u8() != Some(PROPERTY_MAP_VERSION) {
        return properties;
    }
    let Some(count) = decoder.u32() else {
        return properties;
    };
    for _ in 0..count {
        let Some(name) = decoder.string() else {
            break;
        };
        let Some(value) = decode_value(&mut decoder) else {
            break;
        };
        properties.insert(name, value);
    }
    properties
}

/// The property map a `StyleRule` stores on its instance.
pub fn rule_properties(instance: &Instance) -> BTreeMap<String, Variant> {
    match instance.get_property_for_load("PropertiesSerialize") {
        Some(Variant::BinaryString(bytes)) => decode_rule_properties(&bytes),
        _ => BTreeMap::new(),
    }
}

/// Reads one property of a rule.
pub fn rule_property(instance: &Instance, property: &str) -> Option<Variant> {
    let mut properties = rule_properties(instance);
    properties.remove(property)
}

fn table_pairs(table: &Table) -> mlua::Result<Vec<(String, Value)>> {
    let mut pairs = Vec::new();
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = match key {
            Value::String(text) => text
                .to_str()
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                .to_string(),
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "style property names must be strings, got {}",
                    other.type_name()
                )));
            }
        };
        pairs.push((key, value));
    }
    Ok(pairs)
}

fn write_string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn write_udim(out: &mut Vec<u8>, value: rbx_math::UDim) {
    out.extend_from_slice(&value.scale.to_le_bytes());
    out.extend_from_slice(&value.offset.to_le_bytes());
}

fn encode_value(out: &mut Vec<u8>, value: &Variant) -> Result<(), ScriptError> {
    match value {
        Variant::Bool(value) => {
            out.push(1);
            out.push(u8::from(*value));
        }
        Variant::Int32(value) => {
            out.push(2);
            out.extend_from_slice(&value.to_le_bytes());
        }
        Variant::Int64(value) => {
            out.push(3);
            out.extend_from_slice(&value.to_le_bytes());
        }
        Variant::Float32(value) => {
            out.push(4);
            out.extend_from_slice(&value.to_le_bytes());
        }
        Variant::Float64(value) => {
            out.push(5);
            out.extend_from_slice(&value.to_le_bytes());
        }
        Variant::String(value) => {
            out.push(6);
            write_string(out, value);
        }
        Variant::Color3(value) => {
            out.push(7);
            for channel in [value.r, value.g, value.b] {
                out.extend_from_slice(&channel.to_le_bytes());
            }
        }
        Variant::UDim(value) => {
            out.push(8);
            write_udim(out, *value);
        }
        Variant::UDim2(value) => {
            out.push(9);
            write_udim(out, value.x);
            write_udim(out, value.y);
        }
        Variant::Vector2(value) => {
            out.push(10);
            out.extend_from_slice(&value.x.to_le_bytes());
            out.extend_from_slice(&value.y.to_le_bytes());
        }
        Variant::Vector3(value) => {
            out.push(11);
            for channel in [value.x, value.y, value.z] {
                out.extend_from_slice(&channel.to_le_bytes());
            }
        }
        Variant::Enum(EnumValue(value)) => {
            out.push(12);
            out.extend_from_slice(&value.to_le_bytes());
        }
        Variant::Font(value) => {
            out.push(13);
            write_string(out, &value.family);
            out.extend_from_slice(&value.weight.to_le_bytes());
            out.push(match value.style {
                FontStyle::Normal => 0,
                FontStyle::Italic => 1,
            });
            match &value.cached_face_id {
                Some(face) => {
                    out.push(1);
                    write_string(out, face);
                }
                None => out.push(0),
            }
        }
        Variant::NumberRange(value) => {
            out.push(14);
            out.extend_from_slice(&value.min().to_le_bytes());
            out.extend_from_slice(&value.max().to_le_bytes());
        }
        Variant::Rect(value) => {
            out.push(15);
            for point in [value.min(), value.max()] {
                out.extend_from_slice(&point.x.to_le_bytes());
                out.extend_from_slice(&point.y.to_le_bytes());
            }
        }
        Variant::NumberSequence(value) => {
            out.push(16);
            let keypoints = value.keypoints();
            out.extend_from_slice(&(keypoints.len() as u32).to_le_bytes());
            for keypoint in keypoints {
                out.extend_from_slice(&keypoint.time().to_le_bytes());
                out.extend_from_slice(&keypoint.value().to_le_bytes());
                out.extend_from_slice(&keypoint.envelope().to_le_bytes());
            }
        }
        Variant::ColorSequence(value) => {
            out.push(17);
            let keypoints = value.keypoints();
            out.extend_from_slice(&(keypoints.len() as u32).to_le_bytes());
            for keypoint in keypoints {
                out.extend_from_slice(&keypoint.time().to_le_bytes());
                let color = keypoint.value();
                for channel in [color.r, color.g, color.b] {
                    out.extend_from_slice(&channel.to_le_bytes());
                }
            }
        }
        Variant::BrickColor(value) => {
            out.push(18);
            out.extend_from_slice(&value.number.to_le_bytes());
        }
        Variant::ContentId(value) => {
            out.push(19);
            write_string(out, &value.0);
        }
        Variant::Content(rbx_variant::Content::Uri(value)) => {
            out.push(20);
            write_string(out, value);
        }
        other => {
            return Err(ScriptError::UnsupportedValue(format!(
                "{:?} style property value",
                other.ty()
            )));
        }
    }
    Ok(())
}

fn decode_value(decoder: &mut Decoder<'_>) -> Option<Variant> {
    let tag = decoder.u8()?;
    Some(match tag {
        1 => Variant::Bool(decoder.u8()? != 0),
        2 => Variant::Int32(decoder.i32()?),
        3 => Variant::Int64(decoder.i64()?),
        4 => Variant::Float32(decoder.f32()?),
        5 => Variant::Float64(decoder.f64()?),
        6 => Variant::String(decoder.string()?),
        7 => Variant::Color3(rbx_math::Color3::new(
            decoder.f32()?,
            decoder.f32()?,
            decoder.f32()?,
        )),
        8 => Variant::UDim(decoder.udim()?),
        9 => Variant::UDim2(rbx_math::UDim2::new(
            decoder.f32()?,
            decoder.i32()? as f32,
            decoder.f32()?,
            decoder.i32()? as f32,
        )),
        10 => Variant::Vector2(rbx_math::Vector2::new(decoder.f32()?, decoder.f32()?)),
        11 => Variant::Vector3(rbx_math::Vector3::new(
            decoder.f32()?,
            decoder.f32()?,
            decoder.f32()?,
        )),
        12 => Variant::Enum(EnumValue(decoder.u32()?)),
        13 => {
            let family = decoder.string()?;
            let weight = decoder.u16()?;
            let style = match decoder.u8()? {
                1 => FontStyle::Italic,
                _ => FontStyle::Normal,
            };
            let cached_face_id = match decoder.u8()? {
                0 => None,
                _ => Some(decoder.string()?),
            };
            Variant::Font(rbx_variant::Font {
                family,
                weight,
                style,
                cached_face_id,
            })
        }
        14 => {
            let min = decoder.f32()?;
            let max = decoder.f32()?;
            Variant::NumberRange(
                rbx_math::NumberRange::try_new(min, max)
                    .unwrap_or_else(|_| rbx_math::NumberRange::new(min)),
            )
        }
        15 => Variant::Rect(rbx_math::Rect::new(
            rbx_math::Vector2::new(decoder.f32()?, decoder.f32()?),
            rbx_math::Vector2::new(decoder.f32()?, decoder.f32()?),
        )),
        16 => {
            let count = decoder.u32()?;
            let mut keypoints = Vec::with_capacity(count.min(20) as usize);
            for _ in 0..count {
                let time = decoder.f32()?;
                let value = decoder.f32()?;
                let envelope = decoder.f32()?;
                keypoints.push(
                    rbx_math::NumberSequenceKeypoint::new_with_envelope(time, value, envelope)
                        .ok()?,
                );
            }
            Variant::NumberSequence(rbx_math::NumberSequence::from_keypoints(keypoints).ok()?)
        }
        17 => {
            let count = decoder.u32()?;
            let mut keypoints = Vec::with_capacity(count.min(20) as usize);
            for _ in 0..count {
                let time = decoder.f32()?;
                let color = rbx_math::Color3::new(decoder.f32()?, decoder.f32()?, decoder.f32()?);
                keypoints.push(rbx_math::ColorSequenceKeypoint::new(time, color).ok()?);
            }
            Variant::ColorSequence(rbx_math::ColorSequence::from_keypoints(keypoints).ok()?)
        }
        18 => Variant::BrickColor(rbx_math::BrickColor::from_number(decoder.u16()?)),
        19 => Variant::ContentId(rbx_variant::ContentId(decoder.string()?)),
        20 => Variant::Content(rbx_variant::Content::Uri(decoder.string()?)),
        _ => return None,
    })
}

struct Decoder<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Decoder<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let end = self.position.checked_add(count)?;
        let slice = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<String> {
        let length = self.u32()? as usize;
        let bytes = self.take(length)?;
        String::from_utf8(bytes.to_vec()).ok()
    }

    fn udim(&mut self) -> Option<rbx_math::UDim> {
        let scale = self.f32()?;
        let offset = self.i32()?;
        Some(rbx_math::UDim::new(scale, offset as f32))
    }
}

/// The amount of property data accepted for one rule.
const MAX_RULE_PROPERTY_BYTES: usize = 1 << 20;

fn write_rule_property(
    instance: &Instance,
    property: &str,
    value: Option<Variant>,
) -> Result<(), ScriptError> {
    let mut properties = rule_properties(instance);
    match value {
        Some(value) => {
            properties.insert(property.to_owned(), value);
        }
        None => {
            properties.remove(property);
        }
    }
    let bytes = encode_rule_properties(&properties)?;
    if bytes.len() > MAX_RULE_PROPERTY_BYTES {
        return Err(ScriptError::UnsupportedValue(
            "style rule property map exceeds its size limit".to_owned(),
        ));
    }
    instance
        .load_property("PropertiesSerialize", Variant::BinaryString(bytes))
        .map_err(ScriptError::Dom)
}

/// Fires the rule's property-changed events.
fn notify_rule_changed(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
) -> mlua::Result<()> {
    flush(lua, host)?;
    for name in ["StyleRulePropertyChanged", "PropertiesChanged"] {
        crate::signal_api::fire_named(lua, host, instance.referent(), name, Vec::new())?;
    }
    Ok(())
}

/// Wraps one `StyleRule` property-map operation.
fn set_properties(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    table: Table,
) -> mlua::Result<()> {
    let pairs = table_pairs(&table)?;
    for (property, value) in pairs {
        if value.is_nil() {
            write_rule_property(instance, &property, None)?;
            continue;
        }
        let variant = lua_to_variant(lua, host, &value, None)?;
        write_rule_property(instance, &property, Some(variant))?;
    }
    notify_rule_changed(lua, host, instance)
}

fn get_properties(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
) -> mlua::Result<Table> {
    get_properties_from(lua, host, &rule_properties(instance))
}

fn get_properties_from(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    properties: &BTreeMap<String, Variant>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, value) in properties {
        let value = variant_to_lua(lua, host, value)?;
        table.raw_set(name.clone(), value)?;
    }
    Ok(table)
}

/// The rule's property map with `$Token` values resolved through its sheet's
/// derive chain.
fn resolved_properties(instance: &Instance) -> BTreeMap<String, Variant> {
    let mut scopes: Vec<BTreeMap<String, Variant>> = Vec::new();
    scopes.push(
        instance
            .attributes()
            .into_iter()
            .collect::<BTreeMap<_, _>>(),
    );
    let mut sheet = instance.parent();
    while let Some(parent) = sheet {
        if parent.class_name() == "StyleSheet" {
            collect_token_scope(&parent, &mut scopes, 0);
            break;
        }
        sheet = parent.parent();
    }
    rule_properties(instance)
        .into_iter()
        .filter_map(|(name, value)| resolve_tokens(value, &scopes).map(|value| (name, value)))
        .collect()
}

fn collect_token_scope(
    sheet: &Instance,
    scopes: &mut Vec<BTreeMap<String, Variant>>,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    scopes.push(sheet.attributes().into_iter().collect());
    let root = tree_root(sheet);
    let mut derives: Vec<(i32, Instance)> = sheet
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "StyleDerive")
        .filter_map(|child| {
            let priority = match child.get_property_for_load("Priority") {
                Some(Variant::Int32(value)) => value,
                Some(Variant::Float64(value)) => value as i32,
                _ => 0,
            };
            let derived = match child.get_property_for_load("StyleSheet") {
                Some(Variant::Ref(Some(referent))) => find_instance(&root, referent),
                _ => None,
            };
            derived.map(|derived| (priority, derived))
        })
        .collect();
    derives.sort_by_key(|(priority, _)| std::cmp::Reverse(*priority));
    for (_, derive) in derives {
        collect_token_scope(&derive, scopes, depth + 1);
    }
}

/// The style-resolved property queries `Instance:GetStyled` and
/// `Instance:GetStyledPropertyChangedSignal` expose to scripts.
///
/// The integration layer implements this over the same resolved style cascade
/// the renderer uses; `rbx-script` cannot depend on the GUI engine.
pub trait StyledValueProvider {
    /// The winning style value of `property` on `instance`.
    ///
    /// Without a selector the return value excludes values the instance set
    /// itself, so the caller can apply explicit-property precedence. With a
    /// selector the return value is the final value of the named
    /// pseudo-instance.
    fn styled_value(
        &self,
        instance: &Instance,
        property: &str,
        selector: Option<&str>,
    ) -> Option<Variant>;
}

/// The `Instance.StyledPropertiesChanged` event name.
pub(crate) const STYLED_PROPERTIES_CHANGED: &str = "StyledPropertiesChanged";

/// The per-property signal name behind `GetStyledPropertyChangedSignal`.
pub(crate) fn styled_property_signal_name(property: &str) -> String {
    format!("StyledPropertiesChanged\0{property}")
}

/// The topmost ancestor of `instance`.
fn tree_root(instance: &Instance) -> Instance {
    let mut root = instance.clone();
    while let Some(parent) = root.parent() {
        root = parent;
    }
    root
}

/// Finds an instance by referent inside the tree that contains `root`.
fn find_instance(root: &Instance, referent: rbx_variant::Ref) -> Option<Instance> {
    if root.referent() == referent {
        return Some(root.clone());
    }
    for child in root.children() {
        if let Some(found) = find_instance(&child, referent) {
            return Some(found);
        }
    }
    None
}

/// Resolves `$Token` values through the collected scopes.
fn resolve_tokens(value: Variant, scopes: &[BTreeMap<String, Variant>]) -> Option<Variant> {
    let mut current = value;
    for _ in 0..16 {
        let Variant::String(text) = &current else {
            return Some(current);
        };
        let Some(name) = text.strip_prefix('$') else {
            return Some(current);
        };
        let mut found = None;
        for scope in scopes {
            if let Some(value) = scope.get(name) {
                found = Some(value.clone());
                break;
            }
        }
        current = found?;
    }
    None
}

/// The style-sheet members of one instance, or `None` for another class.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    if key == "GetStyled" {
        let host = Rc::clone(host);
        return lua
            .create_function(
                move |lua, (this, name, selector): (AnyUserData, String, Option<String>)| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let selector = selector.filter(|selector| !selector.is_empty());
                    let value = {
                        let provider = host.borrow().styled.clone();
                        provider.and_then(|provider| {
                            provider.styled_value(&instance, &name, selector.as_deref())
                        })
                    };
                    let value = match value {
                        Some(value) => value,
                        None if selector.is_some() => return Ok(Value::Nil),
                        None => {
                            let stored = instance
                                .get_property(&name)
                                .or_else(|| instance.get_property_for_load(&name));
                            match stored {
                                Some(value) => value,
                                None => {
                                    let metadata = host.borrow().metadata.clone();
                                    match metadata.default_property(instance.class_name(), &name) {
                                        Some(value) => value,
                                        None => return Ok(Value::Nil),
                                    }
                                }
                            }
                        }
                    };
                    variant_to_lua(lua, &host, &value).map_err(mlua::Error::from)
                },
            )
            .ok();
    }
    if key == "GetStyledPropertyChangedSignal" {
        let host = Rc::clone(host);
        return lua
            .create_function(move |lua, (this, property): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let signal = crate::signal_api::HostSignal::Named {
                    instance: instance.referent(),
                    name: styled_property_signal_name(&property),
                };
                let value = crate::signal_api::signal_value(lua, &host, signal)
                    .map_err(mlua::Error::from)?;
                Ok(Value::UserData(value))
            })
            .ok();
    }
    match (class, key) {
        ("StyleRule", "SetProperties") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (this, table): (AnyUserData, Table)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                set_properties(lua, &host, &instance, table)
            })
            .ok()
        }
        ("StyleRule", "SetProperty") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (this, name, value): (AnyUserData, String, Value)| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    if value.is_nil() {
                        write_rule_property(&instance, &name, None)?;
                    } else {
                        let variant = lua_to_variant(lua, &host, &value, None)?;
                        write_rule_property(&instance, &name, Some(variant))?;
                    }
                    notify_rule_changed(lua, &host, &instance)
                },
            )
            .ok()
        }
        ("StyleRule", "GetProperties") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                get_properties(lua, &host, &instance)
            })
            .ok()
        }
        ("StyleRule", "GetPropertiesResolved") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let properties = resolved_properties(&instance);
                get_properties_from(lua, &host, &properties)
            })
            .ok()
        }
        ("StyleRule", "GetPropertyResolved") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (this, name): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                match resolved_properties(&instance).remove(&name) {
                    Some(value) => variant_to_lua(lua, &host, &value).map_err(mlua::Error::from),
                    None => Ok(Value::Nil),
                }
            })
            .ok()
        }
        ("StyleRule", "GetProperty") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (this, name): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                match rule_property(&instance, &name) {
                    Some(value) => variant_to_lua(lua, &host, &value).map_err(mlua::Error::from),
                    None => Ok(Value::Nil),
                }
            })
            .ok()
        }
        ("StyleSheet", "GetDerives") | ("StyleRule", "GetDerives") => lua
            .create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let host = this
                    .borrow::<InstanceData>()
                    .map(|data| Rc::clone(&data.host))?;
                let array = lua.create_table()?;
                let mut index = 1;
                for child in instance.children() {
                    if child.class_name() != "StyleDerive" {
                        continue;
                    }
                    let Some(Variant::Ref(Some(referent))) = child.get_property("StyleSheet")
                    else {
                        continue;
                    };
                    let Some(sheet) = host.borrow().instance(referent) else {
                        continue;
                    };
                    array.raw_set(index, instance_value(lua, &host, &sheet)?)?;
                    index += 1;
                }
                Ok(array)
            })
            .ok(),
        ("StyleSheet", "SetDerives") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, list): (AnyUserData, Table)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let mut sheets = Vec::new();
                for pair in list.clone().pairs::<Value, Value>() {
                    let (_, value) = pair?;
                    let Value::UserData(userdata) = value else {
                        return Err(mlua::Error::RuntimeError(
                            "SetDerives expects StyleSheet instances".to_owned(),
                        ));
                    };
                    let sheet = userdata.borrow::<InstanceData>()?.instance.clone();
                    sheets.push(sheet);
                }
                let dom = Rc::clone(&host.borrow().dom);
                for child in instance.children() {
                    if child.class_name() == "StyleDerive" {
                        child.destroy().map_err(ScriptError::Dom)?;
                    }
                }
                let count = sheets.len() as i32;
                for (index, sheet) in sheets.into_iter().enumerate() {
                    let derive = dom.new_instance("StyleDerive").map_err(ScriptError::Dom)?;
                    derive
                        .load_property("Priority", Variant::Int32(count - index as i32))
                        .map_err(ScriptError::Dom)?;
                    derive
                        .load_property("StyleSheet", Variant::Ref(Some(sheet.referent())))
                        .map_err(ScriptError::Dom)?;
                    derive
                        .set_parent(Some(&instance))
                        .map_err(ScriptError::Dom)?;
                }
                Ok(())
            })
            .ok()
        }
        ("StyleSheet" | "StyleRule", "GetStyleRules") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let array = lua.create_table()?;
                let mut index = 1;
                for child in instance.children() {
                    if child.class_name() == "StyleRule" {
                        array.raw_set(index, instance_value(lua, &host, &child)?)?;
                        index += 1;
                    }
                }
                Ok(array)
            })
            .ok()
        }
        ("StyleSheet" | "StyleRule", "InsertStyleRule") => lua
            .create_function(
                move |_, (this, rule, priority): (AnyUserData, AnyUserData, Option<i32>)| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let rule = rule.borrow::<InstanceData>()?.instance.clone();
                    let mut next = 0i32;
                    for child in instance.children() {
                        if child.class_name() == "StyleRule"
                            && let Some(Variant::Int32(value)) = child.get_property("Priority")
                        {
                            next = next.max(value + 1);
                        }
                    }
                    rule.load_property("Priority", Variant::Int32(priority.unwrap_or(next)))
                        .map_err(ScriptError::Dom)?;
                    rule.set_parent(Some(&instance)).map_err(ScriptError::Dom)?;
                    Ok(())
                },
            )
            .ok(),
        ("StyleSheet" | "StyleRule", "SetStyleRules") => lua
            .create_function(move |_, (this, list): (AnyUserData, Table)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                for (next, pair) in list.clone().pairs::<Value, Value>().enumerate() {
                    let (_, value) = pair?;
                    let Value::UserData(userdata) = value else {
                        return Err(mlua::Error::RuntimeError(
                            "SetStyleRules expects StyleRule instances".to_owned(),
                        ));
                    };
                    let rule = userdata.borrow::<InstanceData>()?.instance.clone();
                    rule.load_property("Priority", Variant::Int32(next as i32))
                        .map_err(ScriptError::Dom)?;
                    rule.set_parent(Some(&instance)).map_err(ScriptError::Dom)?;
                }
                Ok(())
            })
            .ok(),
        ("StyleQuery", "SetCondition") | ("StyleQuery", "SetConditions") => {
            let member = key.to_owned();
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (this, name, value): (AnyUserData, Value, Value)| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let conditions = if member == "SetConditions" {
                        let Value::Table(table) = name else {
                            return Err(mlua::Error::RuntimeError(
                                "SetConditions expects a dictionary".to_owned(),
                            ));
                        };
                        table
                            .clone()
                            .pairs::<Value, Value>()
                            .collect::<mlua::Result<Vec<_>>>()?
                    } else {
                        let Value::String(name) = name else {
                            return Err(mlua::Error::RuntimeError(
                                "SetCondition expects a condition name".to_owned(),
                            ));
                        };
                        vec![(Value::String(name), value)]
                    };
                    for (name, value) in conditions {
                        let Value::String(name) = name else {
                            return Err(mlua::Error::RuntimeError(
                                "StyleQuery condition names must be strings".to_owned(),
                            ));
                        };
                        let name = name
                            .to_str()
                            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                            .to_string();
                        if !is_condition(&name) {
                            continue;
                        }
                        if value.is_nil() {
                            let _ = instance.clear_property_for_load(&name);
                            continue;
                        }
                        let variant = match lua_to_variant(lua, &host, &value, None) {
                            Ok(variant) => variant,
                            Err(_) => continue,
                        };
                        instance
                            .load_property(&name, variant)
                            .map_err(ScriptError::Dom)?;
                    }
                    Ok(())
                },
            )
            .ok()
        }
        ("StyleQuery", "GetCondition") => lua
            .create_function(move |lua, (this, name): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let host = this
                    .borrow::<InstanceData>()
                    .map(|data| Rc::clone(&data.host))?;
                match instance.get_property_for_load(&name) {
                    Some(value) => variant_to_lua(lua, &host, &value).map_err(mlua::Error::from),
                    None => Ok(Value::Nil),
                }
            })
            .ok(),
        ("StyleQuery", "GetConditions") => lua
            .create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let host = this
                    .borrow::<InstanceData>()
                    .map(|data| Rc::clone(&data.host))?;
                let table = lua.create_table()?;
                for name in CONDITION_NAMES {
                    if let Some(value) = instance.get_property_for_load(name) {
                        table.raw_set((*name).to_owned(), variant_to_lua(lua, &host, &value)?)?;
                    }
                }
                Ok(table)
            })
            .ok(),
        _ => None,
    }
}

const CONDITION_NAMES: [&str; 8] = [
    "AspectRatioRange",
    "MaxSize",
    "MinSize",
    "PreferredInput",
    "PreferredTextSize",
    "ReducedMotionEnabled",
    "ViewportDisplaySize",
    "ConditionsSerialize",
];

fn is_condition(name: &str) -> bool {
    CONDITION_NAMES.contains(&name)
}

/// A read-only property owned by the style classes.
pub(crate) fn property(
    _lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    if instance.class_name() == "StyleQuery" && key == "IsActive" {
        return Ok(Some(Value::Boolean(style_query_active(instance))));
    }
    Ok(None)
}

/// Whether every condition set on a `StyleQuery` currently holds.
fn style_query_active(instance: &Instance) -> bool {
    let Some(parent) = instance.parent() else {
        return false;
    };
    let Some(Variant::Vector2(parent_size)) = parent.get_property_for_load("AbsoluteSize") else {
        return false;
    };
    let mut active = false;
    if let Some(Variant::Vector2(min)) = instance.get_property_for_load("MinSize") {
        active = true;
        if parent_size.x < min.x || parent_size.y < min.y {
            return false;
        }
    }
    if let Some(Variant::Vector2(max)) = instance.get_property_for_load("MaxSize") {
        active = true;
        if parent_size.x > max.x || parent_size.y > max.y {
            return false;
        }
    }
    if let Some(Variant::NumberRange(range)) = instance.get_property_for_load("AspectRatioRange") {
        active = true;
        if parent_size.y <= 0.0 {
            return false;
        }
        let ratio = parent_size.x / parent_size.y;
        if ratio < range.min() || ratio >= range.max() {
            return false;
        }
    }
    if let Some(Variant::Bool(enabled)) = instance.get_property_for_load("ReducedMotionEnabled") {
        active = true;
        if !enabled {
            return false;
        }
    }
    active
}
