//! Schema declarations for the hidden remote members.
//!
//! `docs/spec/net-application-roblox.md` section 10.1 maps every remote
//! operation onto a hidden instance event:
//!
//! | Operation | Event | Arguments |
//! |:----------|:------|:----------|
//! | remote event, client to server | `OnRemoteServerEvent` | `Tuple` |
//! | remote event, server to client | `OnClientEvent` | `Tuple` |
//! | `InvokeServer` | `RemoteOnInvokeServer` | `Int`, `Instance`, `Tuple` |
//! | `InvokeClient` | `RemoteOnInvokeClient` | `Int`, `Tuple` |
//! | successful return | `RemoteOnInvokeSuccess` | `Int`, `Tuple` |
//! | error return | `RemoteOnInvokeError` | `Int`, `String` |
//!
//! The names come from the reflection API; the mapping is `[INFERENCE]`, as
//! is the event id, which is whatever index the peer's schema assigns. A
//! reflection-built schema has no event lists, so [`with_remote_events`]
//! appends these declarations to the classes a schema already contains. A
//! class the schema does not include is left out; both peers exchange the
//! augmented schema in `0x97`, so both resolve the same ids.

use rbx_reflection::ReflectionDatabase;

use crate::roblox::join::{
    JoinError, JoinSchema, SchemaClass, SchemaEvent, SchemaEventArg, WireType,
};

/// The hidden client-to-server remote event.
pub const EVENT_ON_REMOTE_SERVER: &str = "OnRemoteServerEvent";
/// The visible server-to-client remote event.
pub const EVENT_ON_CLIENT: &str = "OnClientEvent";
/// The server callback invocation event.
pub const EVENT_ON_INVOKE_SERVER: &str = "RemoteOnInvokeServer";
/// The client callback invocation event.
pub const EVENT_ON_INVOKE_CLIENT: &str = "RemoteOnInvokeClient";
/// The successful invocation response event.
pub const EVENT_ON_INVOKE_SUCCESS: &str = "RemoteOnInvokeSuccess";
/// The failed invocation response event.
pub const EVENT_ON_INVOKE_ERROR: &str = "RemoteOnInvokeError";

fn tuple_argument() -> SchemaEventArg {
    SchemaEventArg::new(WireType::TUPLE, 0)
}

fn int_argument() -> SchemaEventArg {
    SchemaEventArg::new(WireType::INT, 0)
}

fn instance_argument() -> SchemaEventArg {
    SchemaEventArg::new(WireType::INSTANCE, 0)
}

fn string_argument() -> SchemaEventArg {
    SchemaEventArg::new(WireType::STRING, 0)
}

fn event_declarations(class: &str) -> Vec<SchemaEvent> {
    match class {
        "RemoteEvent" | "UnreliableRemoteEvent" => vec![
            SchemaEvent::new(EVENT_ON_REMOTE_SERVER, vec![tuple_argument()]),
            SchemaEvent::new(EVENT_ON_CLIENT, vec![tuple_argument()]),
        ],
        "RemoteFunction" => vec![
            SchemaEvent::new(
                EVENT_ON_INVOKE_SERVER,
                vec![int_argument(), instance_argument(), tuple_argument()],
            ),
            SchemaEvent::new(
                EVENT_ON_INVOKE_CLIENT,
                vec![int_argument(), tuple_argument()],
            ),
            SchemaEvent::new(
                EVENT_ON_INVOKE_SUCCESS,
                vec![int_argument(), tuple_argument()],
            ),
            SchemaEvent::new(
                EVENT_ON_INVOKE_ERROR,
                vec![int_argument(), string_argument()],
            ),
        ],
        _ => Vec::new(),
    }
}

fn augmented(class: &SchemaClass) -> SchemaClass {
    let additions = event_declarations(class.name());
    if additions.is_empty() {
        return class.clone();
    }
    let mut events = class.events().to_vec();
    for event in additions {
        if events
            .iter()
            .all(|existing| existing.name() != event.name())
        {
            events.push(event);
        }
    }
    class.clone().with_events(events)
}

/// Appends the hidden remote events to a schema's remote classes.
///
/// A class the schema does not contain is skipped, so a schema for a place
/// with no remote instances is unchanged. Existing declarations with the same
/// names are kept; [`super::RemoteCodec`] reports a mismatch if their argument
/// lists differ from the ones section 10.1 requires.
///
/// # Errors
///
/// Returns the same structural errors as [`JoinSchema::with_classes`].
pub fn with_remote_events(schema: JoinSchema) -> Result<JoinSchema, JoinError> {
    let classes = schema.classes().iter().map(augmented).collect();
    schema.with_classes(classes)
}

/// Builds a reflection schema and adds the hidden remote event declarations.
///
/// The caller still chooses which classes the place needs; pass
/// `"RemoteEvent"`, `"UnreliableRemoteEvent"` and `"RemoteFunction"` when the
/// place uses them.
///
/// # Errors
///
/// Returns [`JoinError::UnknownClass`] for a class the database does not know,
/// and the same structural errors as [`JoinSchema::from_reflection`].
pub fn remote_schema(
    database: &ReflectionDatabase,
    classes: &[&str],
) -> Result<JoinSchema, JoinError> {
    with_remote_events(JoinSchema::from_reflection(database, classes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote_classes() -> Vec<SchemaClass> {
        vec![
            SchemaClass::new("RemoteEvent"),
            SchemaClass::new("UnreliableRemoteEvent"),
            SchemaClass::new("RemoteFunction"),
        ]
    }

    #[test]
    fn declarations_are_appended_once() {
        let schema = JoinSchema::new(remote_classes()).unwrap();
        let schema = with_remote_events(schema).unwrap();
        let schema = with_remote_events(schema).unwrap();
        let event = schema.class("RemoteFunction").unwrap();
        assert_eq!(event.events().len(), 4);
        assert_eq!(event.events()[0].name(), EVENT_ON_INVOKE_SERVER);
        assert_eq!(event.events()[0].arguments().len(), 3);
        assert_eq!(schema.global_event_index(EVENT_ON_INVOKE_SERVER), Some(2));
        assert_eq!(
            schema.class("RemoteEvent").unwrap().events()[0].name(),
            EVENT_ON_REMOTE_SERVER
        );
    }

    #[test]
    fn absent_classes_are_skipped() {
        let schema = JoinSchema::new(vec![SchemaClass::new("Folder")]).unwrap();
        let schema = with_remote_events(schema).unwrap();
        assert_eq!(schema.global_events().len(), 0);
    }
}
