//! `Random` binding.

use mlua::{Lua, MetaMethod, UserData, UserDataMethods, Value, Variadic};
use rbx_math::Vector3;

use super::{LuaType, create_userdata, number_at};

/// A deterministic pseudo-random generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Random {
    state: u64,
}

impl Random {
    fn next_u64(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.state
    }

    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl UserData for LuaType<Random> {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Random");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("NextNumber", |_, random, args: Variadic<Value>| {
            let minimum = number_at(&args, 0, 0.0)? as f64;
            let maximum = number_at(&args, 1, 1.0)? as f64;
            Ok(minimum + random.unit() * (maximum - minimum))
        });
        methods.add_method_mut("NextInteger", |_, random, args: Variadic<Value>| {
            let minimum = number_at(&args, 0, 1.0)? as i64;
            let maximum = number_at(&args, 1, 2_147_483_647.0)? as i64;
            if maximum < minimum {
                return Ok(minimum);
            }
            let span = (maximum - minimum + 1) as u64;
            Ok(minimum + (random.next_u64() % span) as i64)
        });
        methods.add_method_mut("NextUnitVector", |_, random, ()| {
            let x = random.unit() * 2.0 - 1.0;
            let y = random.unit() * 2.0 - 1.0;
            let z = random.unit() * 2.0 - 1.0;
            Ok(LuaType(Vector3::new(x as f32, y as f32, z as f32).unit()))
        });
        methods.add_meta_method(MetaMethod::ToString, |_, _, ()| Ok("Random"))
    }
}

pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, seed: Option<f64>| {
            let state = match seed {
                Some(seed) => seed.to_bits().max(1),
                None => 0x9e37_79b9_7f4a_7c15,
            };
            create_userdata(lua, Random { state })
        })?,
    )?;
    lua.globals().set("Random", table)
}
