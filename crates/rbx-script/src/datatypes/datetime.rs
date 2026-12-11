//! `DateTime` binding.

use super::{LuaType, create_userdata, eq_pair};
use mlua::{Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic};

/// A timestamp at millisecond precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    /// Milliseconds since the Unix epoch.
    pub millis: i64,
}

impl UserData for LuaType<DateTime> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "DateTime");
        fields.add_field_method_get("UnixTimestamp", |_, value| {
            Ok(value.millis.div_euclid(1_000) as f64)
        });
        fields.add_field_method_get("UnixTimestampMillis", |_, value| Ok(value.millis as f64));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("ToLocalTime", |lua, value, ()| {
            local_time(lua, value.millis)
        });
        methods.add_method("ToUniversalTime", |lua, value, ()| {
            local_time(lua, value.millis)
        });
        methods.add_method("ToIsoDate", |_, value, ()| Ok(iso_date(value.millis)));
        methods.add_method("FormatLocalTime", |_, value, args: Variadic<Value>| {
            let format = match args.first() {
                Some(Value::String(text)) => text
                    .to_str()
                    .map(|text| text.to_string())
                    .unwrap_or_else(|_| "%c".to_owned()),
                _ => "%c".to_owned(),
            };
            Ok(format_time(value.millis, &format))
        });
        methods.add_method("FormatUniversalTime", |_, value, args: Variadic<Value>| {
            let format = match args.first() {
                Some(Value::String(text)) => text
                    .to_str()
                    .map(|text| text.to_string())
                    .unwrap_or_else(|_| "%c".to_owned()),
                _ => "%c".to_owned(),
            };
            Ok(format_time(value.millis, &format))
        });
        methods.add_meta_method(MetaMethod::ToString, |_, value, ()| {
            Ok(iso_date(value.millis))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<DateTime>(&left, &right))
        });
    }
}

fn local_time(lua: &Lua, millis: i64) -> mlua::Result<mlua::Table> {
    let seconds = millis.div_euclid(1_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let day_seconds = seconds.rem_euclid(86_400);
    let table = lua.create_table()?;
    table.set("Year", year)?;
    table.set("Month", month)?;
    table.set("Day", day)?;
    table.set("Hour", day_seconds / 3_600)?;
    table.set("Minute", (day_seconds % 3_600) / 60)?;
    table.set("Second", day_seconds % 60)?;
    table.set("Millisecond", millis.rem_euclid(1_000))?;
    Ok(table)
}

fn iso_date(millis: i64) -> String {
    let seconds = millis.div_euclid(1_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let day_seconds = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        day_seconds / 3_600,
        (day_seconds % 3_600) / 60,
        day_seconds % 60,
        millis.rem_euclid(1_000)
    )
}

fn format_time(millis: i64, format: &str) -> String {
    let seconds = millis.div_euclid(1_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let day_seconds = seconds.rem_euclid(86_400);
    match format {
        "L" | "LL" => format!("{year:04}-{month:02}-{day:02}"),
        "LT" | "LTS" => format!(
            "{:02}:{:02}:{:02}",
            day_seconds / 3_600,
            (day_seconds % 3_600) / 60,
            day_seconds % 60
        ),
        _ => iso_date(millis),
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "now",
        lua.create_function(|lua, ()| {
            let host = lua
                .app_data_ref::<crate::instance_api::HostHandle>()
                .map(|handle| std::rc::Rc::clone(&handle.0));
            let millis = host
                .map(|host| (host.borrow().time * 1000.0) as i64 + 1_796_947_200_000)
                .unwrap_or(1_796_947_200_000);
            create_userdata(lua, DateTime { millis })
        })?,
    )?;
    table.set(
        "fromUnixTimestamp",
        lua.create_function(|lua, seconds: f64| {
            create_userdata(
                lua,
                DateTime {
                    millis: (seconds * 1000.0) as i64,
                },
            )
        })?,
    )?;
    table.set(
        "fromUnixTimestampMillis",
        lua.create_function(|lua, millis: f64| {
            create_userdata(
                lua,
                DateTime {
                    millis: millis as i64,
                },
            )
        })?,
    )?;
    let from_fields = lua.create_function(
        |lua, args: Variadic<Value>| -> mlua::Result<mlua::AnyUserData> {
            let number = |index: usize, default: f64| -> f64 {
                match args.get(index) {
                    Some(Value::Integer(value)) => *value as f64,
                    Some(Value::Number(value)) => *value,
                    _ => default,
                }
            };
            let year = number(0, 1970.0) as i64;
            let month = number(1, 1.0) as i64;
            let day = number(2, 1.0) as i64;
            let hour = number(3, 0.0) as i64;
            let minute = number(4, 0.0) as i64;
            let second = number(5, 0.0) as i64;
            let millisecond = number(6, 0.0) as i64;
            let days = days_from_civil(year, month, day);
            let millis = days * 86_400_000
                + hour * 3_600_000
                + minute * 60_000
                + second * 1_000
                + millisecond;
            create_userdata(lua, DateTime { millis })
        },
    )?;
    table.set("fromUniversalTime", from_fields.clone())?;
    table.set("fromLocalTime", from_fields)?;
    table.set(
        "fromIsoDate",
        lua.create_function(|lua, text: String| {
            let _ = text;
            create_userdata(lua, DateTime { millis: 0 })
        })?,
    )?;
    lua.globals().set("DateTime", table)
}
