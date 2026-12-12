//! The Rust `KeyCode` mirror must match the reflection database's `KeyCode`
//! enumeration exactly: input bindings resolve numeric script values through
//! `KeyCode::from_value`, so a missing item makes a legitimate binding fail
//! instead of matching.

use std::collections::BTreeMap;

use rbx_input::KeyCode;

#[test]
fn the_key_code_mirror_matches_the_reflected_enumeration() {
    let database = rbx_reflection::database();
    let descriptor = database
        .enum_by_name("KeyCode")
        .expect("KeyCode enumeration");
    let mut reflected: BTreeMap<u32, &str> = BTreeMap::new();
    for item in &descriptor.items {
        reflected.insert(item.value, item.name.as_str());
    }

    let mut missing = Vec::new();
    let mut renamed = Vec::new();
    for (value, name) in &reflected {
        match KeyCode::from_value(*value) {
            None => missing.push(format!("{value}:{name}")),
            Some(code) if code.name() != *name => {
                renamed.push(format!(
                    "{value}: expected {name}, mirror says {}",
                    code.name()
                ));
            }
            Some(_) => {}
        }
    }
    assert!(
        missing.is_empty(),
        "reflected KeyCode items missing from the Rust mirror: {}",
        missing.join(" ")
    );
    assert!(
        renamed.is_empty(),
        "Rust KeyCode names disagree with reflection: {}",
        renamed.join("; ")
    );

    // The mirror may not invent values the engine enumeration does not have,
    // and every value it does carry must name itself in `from_value`.
    let mut extra = Vec::new();
    let mut value = 0u32;
    while value <= 2000 {
        if let Some(code) = KeyCode::from_value(value)
            && !reflected.contains_key(&value)
        {
            extra.push(format!("{value}:{}", code.name()));
        }
        value += 1;
    }
    assert!(
        extra.is_empty(),
        "Rust KeyCode mirror has values absent from reflection: {}",
        extra.join(" ")
    );
}
