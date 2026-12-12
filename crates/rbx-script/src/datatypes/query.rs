//! `RaycastParams`, `OverlapParams` and `RaycastResult` bindings.
//!
//! The parameter objects are mutable, reusable snapshots: every query reads
//! their current fields. They store `Instance` userdata handles for the filter
//! lists so reading a list back returns the same objects the script supplied.
//!
//! The datatype layer does not own a physics world. [`RaycastParamsData`] and
//! [`OverlapParamsData`] turn themselves into the provider-facing queries of
//! [`crate::world`], resolving each instance to its [`Ref`].

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::Vector3;
use rbx_variant::Ref;

use crate::instance_api::{self, InstanceData};
use crate::world::{OverlapQuery, QueryFilter, RaycastQuery};

use super::{DatatypeError, create_userdata, describe};

/// The mutable state behind a `RaycastParams` userdata.
#[derive(Clone)]
pub(crate) struct RaycastParamsData {
    /// `ExcludeInstances`; `None` is the unset state.
    pub(crate) exclude_instances: Option<Vec<AnyUserData>>,
    /// `IncludeInstances`; `None` is the unset state and `Some(empty)` means
    /// nothing is included.
    pub(crate) include_instances: Option<Vec<AnyUserData>>,
    /// The legacy `FilterDescendantsInstances` list.
    pub(crate) filter_descendants: Vec<AnyUserData>,
    /// Legacy `FilterType`: `0` is `Exclude`, `1` is `Include`.
    pub(crate) filter_type: u32,
    /// Whether terrain water is ignored. Terrain is not modelled.
    pub(crate) ignore_water: bool,
    /// The query's collision group.
    pub(crate) collision_group: String,
    /// Use `CanCollide` instead of `CanQuery`.
    pub(crate) respect_can_collide: bool,
    /// Ignore both query properties.
    pub(crate) brute_force_all_slow: bool,
    /// Sphere radius substituted for a bare ray.
    pub(crate) margin: f32,
    /// Cast-shape scale gradient.
    pub(crate) size_gradient: f32,
}

impl Default for RaycastParamsData {
    fn default() -> Self {
        Self {
            exclude_instances: None,
            include_instances: None,
            filter_descendants: Vec::new(),
            filter_type: 0,
            ignore_water: false,
            collision_group: "Default".to_owned(),
            respect_can_collide: false,
            brute_force_all_slow: false,
            margin: 0.0,
            size_gradient: 0.0,
        }
    }
}

impl RaycastParamsData {
    /// The provider-facing snapshot, with instance lists resolved to refs.
    pub(crate) fn to_query(&self) -> RaycastQuery {
        RaycastQuery {
            filter: filter_snapshot(
                &self.exclude_instances,
                &self.include_instances,
                &self.filter_descendants,
                self.filter_type,
                &self.collision_group,
                self.respect_can_collide,
                self.brute_force_all_slow,
            ),
            margin: self.margin,
            size_gradient: self.size_gradient,
            ignore_water: self.ignore_water,
        }
    }
}

/// The mutable state behind an `OverlapParams` userdata.
#[derive(Clone)]
pub(crate) struct OverlapParamsData {
    /// `ExcludeInstances`; `None` is the unset state.
    pub(crate) exclude_instances: Option<Vec<AnyUserData>>,
    /// `IncludeInstances`; `None` is the unset state and `Some(empty)` means
    /// nothing is included.
    pub(crate) include_instances: Option<Vec<AnyUserData>>,
    /// The legacy `FilterDescendantsInstances` list.
    pub(crate) filter_descendants: Vec<AnyUserData>,
    /// Legacy `FilterType`: `0` is `Exclude`, `1` is `Include`.
    pub(crate) filter_type: u32,
    /// Result cap; `0` means unlimited.
    pub(crate) max_parts: i64,
    /// Query-volume expansion before clamping.
    pub(crate) tolerance: f32,
    /// The query's collision group.
    pub(crate) collision_group: String,
    /// Use `CanCollide` instead of `CanQuery`.
    pub(crate) respect_can_collide: bool,
    /// Ignore both query properties.
    pub(crate) brute_force_all_slow: bool,
}

impl Default for OverlapParamsData {
    fn default() -> Self {
        Self {
            exclude_instances: None,
            include_instances: None,
            filter_descendants: Vec::new(),
            filter_type: 0,
            max_parts: 0,
            tolerance: 0.0,
            collision_group: "Default".to_owned(),
            respect_can_collide: false,
            brute_force_all_slow: false,
        }
    }
}

impl OverlapParamsData {
    /// The provider-facing snapshot, with instance lists resolved to refs.
    pub(crate) fn to_query(&self) -> OverlapQuery {
        OverlapQuery {
            filter: filter_snapshot(
                &self.exclude_instances,
                &self.include_instances,
                &self.filter_descendants,
                self.filter_type,
                &self.collision_group,
                self.respect_can_collide,
                self.brute_force_all_slow,
            ),
            max_parts: usize::try_from(self.max_parts.max(0)).unwrap_or(usize::MAX),
            tolerance: self.tolerance,
        }
    }
}

/// Applies the include/exclude union rule of `physics.md` section 3.11.1.
fn filter_snapshot(
    exclude_instances: &Option<Vec<AnyUserData>>,
    include_instances: &Option<Vec<AnyUserData>>,
    legacy: &[AnyUserData],
    filter_type: u32,
    collision_group: &str,
    respect_can_collide: bool,
    brute_force_all_slow: bool,
) -> QueryFilter {
    let legacy_refs: Vec<Ref> = legacy.iter().filter_map(referent_of).collect();
    let include = include_instances
        .as_ref()
        .map(|list| list.iter().filter_map(referent_of).collect::<Vec<Ref>>());
    let include = if filter_type == 1 {
        match include {
            Some(mut list) => {
                list.extend(legacy_refs.iter().copied());
                Some(list)
            }
            None => Some(legacy_refs.clone()),
        }
    } else {
        include
    };
    let mut exclude: Vec<Ref> = exclude_instances
        .as_ref()
        .map(|list| list.iter().filter_map(referent_of).collect())
        .unwrap_or_default();
    if filter_type == 0 {
        exclude.extend(legacy_refs);
    }
    QueryFilter {
        include,
        exclude,
        collision_group: collision_group.to_owned(),
        respect_can_collide,
        brute_force_all_slow,
    }
}

/// The instance identity behind a stored filter handle.
fn referent_of(value: &AnyUserData) -> Option<Ref> {
    value
        .borrow::<InstanceData>()
        .ok()
        .map(|data| data.instance.referent())
}

/// One `RaycastResult` userdata.
pub(crate) struct RaycastResultData {
    /// The hit `BasePart` object.
    pub(crate) instance: AnyUserData,
    /// World-space contact point.
    pub(crate) position: Vector3,
    /// Outward unit normal.
    pub(crate) normal: Vector3,
    /// Cast travel before contact.
    pub(crate) distance: f32,
    /// The hit part's `Enum.Material` value.
    pub(crate) material: u32,
}

impl UserData for RaycastParamsData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "RaycastParams");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = member_name(&key, "RaycastParams")?;
            raycast_field(lua, this, &key)
        });
        methods.add_meta_method_mut(
            MetaMethod::NewIndex,
            |_, this, (key, value): (Value, Value)| {
                let key = member_name(&key, "RaycastParams")?;
                write_raycast_field(this, &key, value)
            },
        );
        methods.add_method_mut("AddToFilter", |_, this, value: Value| {
            let additions = instance_list(&value, "AddToFilter")?;
            append_unique(&mut this.filter_descendants, additions);
            Ok(())
        });
    }
}

impl UserData for OverlapParamsData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "OverlapParams");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = member_name(&key, "OverlapParams")?;
            overlap_field(lua, this, &key)
        });
        methods.add_meta_method_mut(
            MetaMethod::NewIndex,
            |_, this, (key, value): (Value, Value)| {
                let key = member_name(&key, "OverlapParams")?;
                write_overlap_field(this, &key, value)
            },
        );
        methods.add_method_mut("AddToFilter", |_, this, value: Value| {
            let additions = instance_list(&value, "AddToFilter")?;
            append_unique(&mut this.filter_descendants, additions);
            Ok(())
        });
    }
}

impl UserData for RaycastResultData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "RaycastResult");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = member_name(&key, "RaycastResult")?;
            match key.as_str() {
                "Instance" => Ok(Value::UserData(this.instance.clone())),
                "Position" => Ok(Value::UserData(create_userdata(lua, this.position)?)),
                "Normal" => Ok(Value::UserData(create_userdata(lua, this.normal)?)),
                "Distance" => Ok(Value::Number(f64::from(this.distance))),
                "Material" => material_value(lua, this.material),
                _ => Err(unknown_member("RaycastResult", &key)),
            }
        });
    }
}

/// Reads a string member name from a datatype `__index`/`__newindex`.
fn member_name(value: &Value, class: &str) -> mlua::Result<String> {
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

fn unknown_member(class: &str, member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("{member} is not a valid member of {class}"))
}

fn raycast_field(lua: &Lua, data: &RaycastParamsData, key: &str) -> mlua::Result<Value> {
    match key {
        "ExcludeInstances" => optional_instance_table(lua, &data.exclude_instances),
        "IncludeInstances" => optional_instance_table(lua, &data.include_instances),
        "FilterDescendantsInstances" => instance_table(lua, &data.filter_descendants),
        "FilterType" => filter_type_value(lua, data.filter_type),
        "IgnoreWater" => Ok(Value::Boolean(data.ignore_water)),
        "CollisionGroup" => Ok(Value::String(lua.create_string(&data.collision_group)?)),
        "RespectCanCollide" => Ok(Value::Boolean(data.respect_can_collide)),
        "BruteForceAllSlow" => Ok(Value::Boolean(data.brute_force_all_slow)),
        "Margin" => Ok(Value::Number(f64::from(data.margin))),
        "SizeGradient" => Ok(Value::Number(f64::from(data.size_gradient))),
        _ => Err(unknown_member("RaycastParams", key)),
    }
}

fn overlap_field(lua: &Lua, data: &OverlapParamsData, key: &str) -> mlua::Result<Value> {
    match key {
        "ExcludeInstances" => optional_instance_table(lua, &data.exclude_instances),
        "IncludeInstances" => optional_instance_table(lua, &data.include_instances),
        "FilterDescendantsInstances" => instance_table(lua, &data.filter_descendants),
        "FilterType" => filter_type_value(lua, data.filter_type),
        "MaxParts" => Ok(Value::Integer(data.max_parts)),
        "Tolerance" => Ok(Value::Number(f64::from(data.tolerance))),
        "CollisionGroup" => Ok(Value::String(lua.create_string(&data.collision_group)?)),
        "RespectCanCollide" => Ok(Value::Boolean(data.respect_can_collide)),
        "BruteForceAllSlow" => Ok(Value::Boolean(data.brute_force_all_slow)),
        _ => Err(unknown_member("OverlapParams", key)),
    }
}

fn write_raycast_field(data: &mut RaycastParamsData, key: &str, value: Value) -> mlua::Result<()> {
    match key {
        "ExcludeInstances" => data.exclude_instances = optional_instance_list(&value, key)?,
        "IncludeInstances" => data.include_instances = optional_instance_list(&value, key)?,
        "FilterDescendantsInstances" => {
            data.filter_descendants = instance_list(&value, key)?;
        }
        "FilterType" => data.filter_type = filter_type_number(&value)?,
        "IgnoreWater" => data.ignore_water = boolean(&value, key)?,
        "CollisionGroup" => {
            data.collision_group = super::string(&value).map_err(mlua::Error::from)?
        }
        "RespectCanCollide" => data.respect_can_collide = boolean(&value, key)?,
        "BruteForceAllSlow" => data.brute_force_all_slow = boolean(&value, key)?,
        "Margin" => data.margin = super::number(&value).map_err(mlua::Error::from)?,
        "SizeGradient" => {
            data.size_gradient = super::number(&value).map_err(mlua::Error::from)?;
        }
        _ => return Err(unknown_member("RaycastParams", key)),
    }
    Ok(())
}

fn write_overlap_field(data: &mut OverlapParamsData, key: &str, value: Value) -> mlua::Result<()> {
    match key {
        "ExcludeInstances" => data.exclude_instances = optional_instance_list(&value, key)?,
        "IncludeInstances" => data.include_instances = optional_instance_list(&value, key)?,
        "FilterDescendantsInstances" => {
            data.filter_descendants = instance_list(&value, key)?;
        }
        "FilterType" => data.filter_type = filter_type_number(&value)?,
        "MaxParts" => data.max_parts = integer_value(&value, key)?,
        "Tolerance" => data.tolerance = super::number(&value).map_err(mlua::Error::from)?,
        "CollisionGroup" => {
            data.collision_group = super::string(&value).map_err(mlua::Error::from)?
        }
        "RespectCanCollide" => data.respect_can_collide = boolean(&value, key)?,
        "BruteForceAllSlow" => data.brute_force_all_slow = boolean(&value, key)?,
        _ => return Err(unknown_member("OverlapParams", key)),
    }
    Ok(())
}

fn boolean(value: &Value, member: &str) -> mlua::Result<bool> {
    match value {
        Value::Boolean(value) => Ok(*value),
        other => Err(mlua::Error::RuntimeError(format!(
            "property {member} expects a boolean, got {}",
            describe(other)
        ))),
    }
}

fn integer_value(value: &Value, member: &str) -> mlua::Result<i64> {
    match value {
        Value::Integer(value) => Ok(*value),
        Value::Number(value) if value.is_finite() => Ok(*value as i64),
        other => Err(mlua::Error::RuntimeError(format!(
            "property {member} expects a number, got {}",
            describe(other)
        ))),
    }
}

fn filter_type_number(value: &Value) -> mlua::Result<u32> {
    let number = match value {
        Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => {
            userdata
                .borrow::<crate::enum_api::EnumItemData>()
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                .value
        }
        Value::Integer(value) if *value >= 0 => *value as u32,
        Value::Number(value) if value.is_finite() && *value >= 0.0 => *value as u32,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "property FilterType expects a RaycastFilterType, got {}",
                describe(other)
            )));
        }
    };
    if number > 1 {
        return Err(mlua::Error::RuntimeError(
            "property FilterType expects RaycastFilterType.Exclude or .Include".to_owned(),
        ));
    }
    Ok(number)
}

fn filter_type_value(lua: &Lua, value: u32) -> mlua::Result<Value> {
    let (item_name, item_value) = if value == 1 {
        ("Include", 1)
    } else {
        ("Exclude", 0)
    };
    if let Ok(host) = instance_api::host_from_lua(lua)
        && host
            .borrow()
            .metadata
            .enum_items("RaycastFilterType")
            .is_some()
        && let Ok(item) = crate::enum_api::item_value(lua, &host, "RaycastFilterType", item_name)
    {
        return Ok(Value::UserData(item));
    }
    Ok(Value::Integer(item_value))
}

pub(crate) fn material_value(lua: &Lua, value: u32) -> mlua::Result<Value> {
    if let Ok(host) = instance_api::host_from_lua(lua) {
        let name = host
            .borrow()
            .metadata
            .enum_items("Material")
            .and_then(|items| {
                items
                    .into_iter()
                    .find(|(_, item)| *item == value)
                    .map(|(name, _)| name)
            });
        if let Some(name) = name {
            let item = crate::enum_api::item_value(lua, &host, "Material", &name)?;
            return Ok(Value::UserData(item));
        }
    }
    Ok(Value::Integer(i64::from(value)))
}

fn optional_instance_list(value: &Value, member: &str) -> mlua::Result<Option<Vec<AnyUserData>>> {
    match value {
        Value::Nil => Ok(None),
        value => instance_list(value, member).map(Some),
    }
}

fn instance_list(value: &Value, member: &str) -> mlua::Result<Vec<AnyUserData>> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "property {member} expects an array of Instances, got {}",
            describe(value)
        )));
    };
    let mut instances = Vec::new();
    for item in table.clone().sequence_values::<Value>() {
        let item = item.map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
        match item {
            Value::UserData(userdata) if userdata.is::<InstanceData>() => {
                instances.push(userdata);
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "property {member} expects Instances, got {}",
                    describe(&other)
                )));
            }
        }
    }
    Ok(instances)
}

fn append_unique(target: &mut Vec<AnyUserData>, additions: Vec<AnyUserData>) {
    for addition in additions {
        let referent = referent_of(&addition);
        let exists = target
            .iter()
            .any(|existing| match (referent_of(existing), referent) {
                (Some(existing), Some(referent)) => existing == referent,
                _ => false,
            });
        if !exists {
            target.push(addition);
        }
    }
}

fn instance_table(lua: &Lua, instances: &[AnyUserData]) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    for (index, instance) in instances.iter().enumerate() {
        table.raw_set(index + 1, Value::UserData(instance.clone()))?;
    }
    Ok(Value::Table(table))
}

fn optional_instance_table(lua: &Lua, instances: &Option<Vec<AnyUserData>>) -> mlua::Result<Value> {
    match instances {
        Some(instances) => instance_table(lua, instances),
        None => Ok(Value::Nil),
    }
}

/// Installs the three constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let raycast = lua.create_table()?;
    raycast.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            if !args.is_empty() {
                return Err(DatatypeError::InvalidArgument(
                    "RaycastParams.new accepts no arguments".to_owned(),
                )
                .into());
            }
            lua.create_userdata(RaycastParamsData::default())
        })?,
    )?;
    lua.globals().set("RaycastParams", raycast)?;

    let overlap = lua.create_table()?;
    overlap.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            if !args.is_empty() {
                return Err(DatatypeError::InvalidArgument(
                    "OverlapParams.new accepts no arguments".to_owned(),
                )
                .into());
            }
            lua.create_userdata(OverlapParamsData::default())
        })?,
    )?;
    lua.globals().set("OverlapParams", overlap)?;
    Ok(())
}
