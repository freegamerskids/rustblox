//! Join-data application layer over the in-memory Roblox session.

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, Vector3};
use rbx_net::roblox::join::{
    DeferredStrings, JoinData, JoinError, JoinInstance, JoinSchema, NetValueLimits, NetworkValue,
    SchemaClass, SchemaEnum, SchemaProperty, StringCache, WireType,
};
use rbx_net::roblox::{
    ClientConfig, ClientSession, Error, Globals, Impairment, MemoryTransport, Referent,
    ServerConfig, ServerSession, TicketRequest, TicketVerdict, TicketVerifier, VerifiedIdentity,
};
use rbx_variant::{Content, EnumValue, ProtectedString, Variant};

fn test_schema() -> JoinSchema {
    JoinSchema::from_reflection(
        rbx_reflection::database(),
        &["Model", "Part", "Script", "ClickDetector", "Folder"],
    )
    .expect("reflection schema")
}

fn accepting_verifier() -> Box<dyn TicketVerifier> {
    Box::new(|request: &TicketRequest<'_>| {
        if request.ticket == b"TICKET" {
            TicketVerdict::Accepted(VerifiedIdentity {
                player_id: request.player_id,
            })
        } else {
            TicketVerdict::Rejected(rbx_net::roblox::JoinRejection::InvalidTicket)
        }
    })
}

struct Harness {
    client: ClientSession,
    server: ServerSession,
    now: u64,
}

impl Harness {
    fn new(schema: &JoinSchema) -> Self {
        let (client_transport, server_transport) =
            MemoryTransport::pair_with(7, Impairment::perfect());
        let client = ClientSession::new(
            Box::new(client_transport),
            MemoryTransport::SERVER,
            0x0123_4567_89AB_CDEF,
            ClientConfig {
                ticket: b"TICKET".to_vec(),
                player_id: 12_345,
                ..ClientConfig::default()
            },
        );
        let server = ServerSession::new(
            Box::new(server_transport),
            0x0FED_CBA9_8765_4321,
            ServerConfig {
                schema: schema
                    .encode(&NetValueLimits::DEFAULT)
                    .expect("schema bytes"),
                globals: Globals {
                    peer_id: 1,
                    ..Globals::default()
                },
                ..ServerConfig::default()
            },
            accepting_verifier(),
        );
        Self {
            client,
            server,
            now: 0,
        }
    }

    fn poll(&mut self) -> Result<(), Error> {
        self.now += 1;
        let now = self.now;
        self.client.poll(now)?;
        self.server.poll(now)?;
        Ok(())
    }

    fn join(&mut self) -> Result<(), Error> {
        for _ in 0..60_000 {
            if self.client.is_joined() && self.server.is_joined() {
                return Ok(());
            }
            self.poll()?;
        }
        Err(Error::State("join did not complete"))
    }

    fn deliver_join_data(
        &mut self,
        data: &JoinData,
        schema: &JoinSchema,
    ) -> Result<JoinData, Error> {
        let now = self.now + 1;
        self.server.send_join_data(now, data, schema)?;
        for _ in 0..2_000 {
            self.poll()?;
            if !self.client.join_data_bodies().is_empty() {
                let delivered_schema = JoinSchema::decode(
                    &self.client.schema().expect("schema arrived").bytes,
                    &NetValueLimits::DEFAULT,
                )
                .expect("schema decodes");
                assert_eq!(&delivered_schema, schema);
                return Ok(self
                    .client
                    .decode_join_data(&delivered_schema)
                    .expect("join data decodes"));
            }
        }
        Err(Error::State("join data did not arrive"))
    }
}

fn build_dom() -> (Dom, Instance, Instance, Instance, Instance) {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let model = dom.new_instance_with_parent("Model", Some(&root)).unwrap();
    let part = dom.new_instance_with_parent("Part", Some(&model)).unwrap();
    let script = dom
        .new_instance_with_parent("Script", Some(&model))
        .unwrap();
    let click = dom
        .new_instance_with_parent("ClickDetector", Some(&part))
        .unwrap();
    let folder = dom
        .new_instance_with_parent("Folder", Some(&model))
        .unwrap();
    part.set_property("Name", Variant::String("Part".to_owned()))
        .unwrap();
    part.set_property("Anchored", Variant::Bool(true)).unwrap();
    part.set_property(
        "CFrame",
        Variant::CFrame(CFrame::from_components(
            1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0,
        )),
    )
    .unwrap();
    part.set_property("Material", Variant::Enum(EnumValue(256)))
        .unwrap();
    part.set_property("Velocity", Variant::Vector3(Vector3::new(0.5, -1.0, 2.0)))
        .unwrap();
    script
        .set_property(
            "Source",
            Variant::ProtectedString(ProtectedString("print('hi')".to_owned())),
        )
        .unwrap();
    click
        .set_property(
            "CursorIconContent",
            Variant::Content(Content::Uri("rbxassetid://12345".to_owned())),
        )
        .unwrap();
    folder
        .set_property("IconTint", Variant::Color3(Color3::new(0.1, 0.2, 0.3)))
        .unwrap();
    model
        .set_property("PrimaryPart", Variant::Ref(Some(part.referent())))
        .unwrap();
    (dom, model, part, script, click)
}

fn find(instance: &Instance, name: &str) -> Option<Instance> {
    for child in instance.children() {
        if child.name() == name {
            return Some(child);
        }
        if let Some(found) = find(&child, name) {
            return Some(found);
        }
    }
    None
}

#[test]
fn dom_round_trip_over_the_session() {
    let schema = test_schema();
    let (dom, model, part, script, click) = build_dom();
    let tree = rbx_formats::dom::dom_to_tree([&model]).expect("tree export");
    let join = JoinData::from_tree(&tree, &schema, 1, &NetValueLimits::DEFAULT)
        .expect("join data from tree");
    assert_eq!(join.len(), 5, "model, part, script, click detector, folder");

    let mut harness = Harness::new(&schema);
    harness.join().expect("join");
    let decoded = harness.deliver_join_data(&join, &schema).expect("delivery");

    assert_eq!(decoded, join);

    // Every property the decoded tree kept must equal the exported value.
    let decoded_tree = decoded.to_tree().expect("decoded tree");
    assert_eq!(decoded_tree.roots.len(), 1);
    let original_by_name: std::collections::HashMap<String, &rbx_formats::Item> = tree
        .items
        .values()
        .map(|item| {
            let name = match item.properties.get("Name") {
                Some(Variant::String(name)) => name.clone(),
                _ => panic!("name"),
            };
            (format!("{}:{}", item.class, name), item)
        })
        .collect();
    for item in decoded_tree.items.values() {
        let name = match item.properties.get("Name") {
            Some(Variant::String(name)) => name.clone(),
            _ => panic!("decoded name"),
        };
        let key = format!("{}:{}", item.class, name);
        let original = original_by_name
            .get(&key)
            .unwrap_or_else(|| panic!("missing original {key}"));
        for (property, value) in &item.properties {
            if let Some(original_value) = original.properties.get(property) {
                assert_eq!(
                    value, original_value,
                    "property {key}.{property} did not round-trip"
                );
            }
        }
    }

    let imported = Dom::with_reflection();
    let report = decoded
        .import_into(&imported, Some(&imported.root()))
        .expect("import");
    assert!(report.skipped.is_empty(), "skipped: {:?}", report.skipped);
    let imported_model = find(&imported.root(), "Model").expect("model");
    let imported_part = find(&imported.root(), "Part").expect("part");
    let imported_script = find(&imported.root(), "Script").expect("script");
    let imported_click = find(&imported.root(), "ClickDetector").expect("click");
    let imported_folder = find(&imported.root(), "Folder").expect("folder");

    assert_eq!(imported_part.class_name(), "Part");
    assert_eq!(imported_part.name(), "Part");
    assert_eq!(
        imported_part.get_property("Anchored"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        imported_part.get_property("CFrame"),
        Some(Variant::CFrame(CFrame::from_components(
            1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0
        )))
    );
    assert_eq!(
        imported_part.get_property("Material"),
        Some(Variant::Enum(EnumValue(256)))
    );
    assert_eq!(
        imported_part.get_property("Velocity"),
        Some(Variant::Vector3(Vector3::new(0.5, -1.0, 2.0)))
    );
    assert_eq!(
        imported_script.get_property("Source"),
        Some(Variant::ProtectedString(ProtectedString(
            "print('hi')".to_owned()
        )))
    );
    assert_eq!(
        imported_click.get_property("CursorIconContent"),
        Some(Variant::Content(Content::Uri(
            "rbxassetid://12345".to_owned()
        )))
    );
    assert_eq!(
        imported_folder.get_property("IconTint"),
        Some(Variant::Color3(Color3::new(0.1, 0.2, 0.3)))
    );
    assert_eq!(
        imported_model.get_property("PrimaryPart"),
        Some(Variant::Ref(Some(imported_part.referent())))
    );
    assert_eq!(part.class_name(), "Part");
    assert_eq!(script.name(), "Script");
    assert_eq!(click.class_name(), "ClickDetector");
    assert_eq!(dom.root().children().len(), 1);
}

#[test]
fn t8_vector_and_schema_vectors_pass() {
    let schema = JoinSchema::new(vec![
        SchemaClass::new("A"),
        SchemaClass::new("B"),
        SchemaClass::new("C"),
        SchemaClass::new("Folder"),
    ])
    .unwrap();
    let body = [
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x13, 0x00, 0x00, 0x00, 0x0A, 0x28, 0xB5, 0x2F,
        0xFD, 0x20, 0x0A, 0x51, 0x00, 0x00, 0x01, 0x42, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0xFF,
        0x00,
    ];
    let decoded = JoinData::decode(&schema, &body, &NetValueLimits::DEFAULT).unwrap();
    assert_eq!(
        decoded.instances,
        vec![JoinInstance::new(
            Referent {
                peer: 1,
                instance: 66
            },
            "Folder",
            Referent::NULL
        )]
    );
    let encoded = decoded.encode(&schema, &NetValueLimits::DEFAULT).unwrap();
    let decompressed = rbx_raknet::roblox::decompress_zstd(
        &encoded[12..],
        u32::from_be_bytes([encoded[8], encoded[9], encoded[10], encoded[11]]) as usize,
        NetValueLimits::DEFAULT.max_decompressed_bytes,
    )
    .unwrap();
    assert_eq!(
        decompressed,
        vec![0x01, 0x42, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0xFF, 0x00]
    );

    // The schema body itself round-trips and uses the Profile B framing.
    let schema = test_schema();
    let bytes = schema.encode(&NetValueLimits::DEFAULT).unwrap();
    assert_eq!(bytes[0], rbx_net::roblox::join::SCHEMA_VERSION);
    assert_eq!(
        JoinSchema::decode(&bytes, &NetValueLimits::DEFAULT).unwrap(),
        schema
    );
}

#[test]
fn malformed_join_data_never_panics() {
    let schema = test_schema();
    let body = JoinData::decode(
        &schema,
        &[
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x13, 0x00, 0x00, 0x00, 0x0A, 0x28, 0xB5,
            0x2F, 0xFD, 0x20, 0x0A, 0x51, 0x00, 0x00, 0x01, 0x42, 0x00, 0x00, 0x00, 0x03, 0x00,
            0x00, 0xFF, 0x00,
        ],
        &NetValueLimits::DEFAULT,
    )
    .unwrap();
    let record = body.instances[0].clone();
    let mut instance = JoinInstance::new(
        Referent {
            peer: 1,
            instance: 66,
        },
        "Folder",
        Referent::NULL,
    );
    instance.delete_on_disconnect = record.delete_on_disconnect;
    assert_eq!(instance, record);

    // Truncation sweep over a real encoded body.
    let encoded = body.encode(&schema, &NetValueLimits::DEFAULT).unwrap();
    for length in 0..encoded.len() {
        let _ = JoinData::decode(&schema, &encoded[..length], &NetValueLimits::DEFAULT);
    }
    assert!(JoinData::decode(&schema, &encoded, &NetValueLimits::DEFAULT).is_ok());

    // Every single-byte mutation of the stored record is typed (or accepted).
    let stored = vec![0x01, 0x42, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0xFF, 0x00];
    for position in 0..stored.len() {
        for value in 0..=u8::MAX {
            let mut mutated = stored.clone();
            mutated[position] = value;
            let mut framed = Vec::with_capacity(12 + mutated.len());
            framed.extend_from_slice(&1u32.to_be_bytes());
            framed.extend_from_slice(&0u32.to_be_bytes());
            framed.extend_from_slice(&(mutated.len() as u32).to_be_bytes());
            framed.extend_from_slice(&mutated);
            let _ = JoinData::decode(&schema, &framed, &NetValueLimits::DEFAULT);
        }
    }

    // An empty snapshot is the zero word alone.
    let schema = JoinSchema::default()
        .with_enums(vec![SchemaEnum::new("E", 2)])
        .unwrap()
        .with_classes(vec![SchemaClass::new("C")])
        .unwrap();
    let body = 0u32.to_be_bytes();
    assert!(
        JoinData::decode(&schema, &body, &NetValueLimits::DEFAULT)
            .unwrap()
            .instances
            .is_empty()
    );
    let _ = NetworkValue::Nil;
    let _ = WireType::NIL;
    let _ = DeferredStrings::new();
    let _ = StringCache::new();
}

#[test]
fn unsupported_values_are_reported() {
    let schema = JoinSchema::default()
        .with_classes(vec![SchemaClass::new("Instance").with_properties(vec![
            SchemaProperty::new("AttributesReplicate", WireType::STRING),
        ])])
        .unwrap();
    let tree = rbx_formats::Tree {
        roots: vec![rbx_variant::Ref::new(1).unwrap()],
        items: [(
            rbx_variant::Ref::new(1).unwrap(),
            rbx_formats::Item {
                referent: rbx_variant::Ref::new(1).unwrap(),
                class: "Instance".to_owned(),
                properties: [(
                    "AttributesReplicate".to_owned(),
                    Variant::Attributes(Default::default()),
                )]
                .into(),
                children: Vec::new(),
                parent: None,
            },
        )]
        .into(),
        metadata: Default::default(),
    };
    let error = JoinData::from_tree(&tree, &schema, 1, &NetValueLimits::DEFAULT).unwrap_err();
    assert!(
        matches!(error, JoinError::UnsupportedValue { .. }),
        "{error:?}"
    );
}

#[test]
fn join_data_batches_split_at_the_body_cap() {
    let schema = test_schema();
    let mut data = JoinData::new(1);
    for index in 1..=10u32 {
        data.instances.push(JoinInstance::new(
            Referent {
                peer: 1,
                instance: index,
            },
            "Model",
            Referent::NULL,
        ));
    }
    let batches = data
        .encode_batches(&schema, &NetValueLimits::DEFAULT, 40)
        .unwrap();
    assert!(batches.len() > 1);
    for batch in &batches {
        assert!(batch.len() <= 40);
        let decoded = JoinData::decode(&schema, batch, &NetValueLimits::DEFAULT).unwrap();
        assert!(!decoded.instances.is_empty());
    }
    let joined = JoinData::decode_many(&schema, &batches, &NetValueLimits::DEFAULT).unwrap();
    assert_eq!(joined.instances.len(), 10);
}
