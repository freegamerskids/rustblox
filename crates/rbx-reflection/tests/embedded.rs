//! Spot checks against the committed reflection database.

use rbx_reflection::{
    ClassTag, DefaultSource, PropertyValueType, ReflectionDatabase, database, embedded_bytes,
};
use rbx_variant::{EnumValue, Variant, VariantType};

#[test]
fn embedded_database_decodes() {
    let decoded = ReflectionDatabase::decode(embedded_bytes()).expect("embedded database decodes");
    assert_eq!(
        decoded.provenance().format_version,
        rbx_reflection::FORMAT_VERSION
    );
    assert_eq!(
        decoded.provenance().client_version,
        "0.750.0.7502041",
        "the committed database records the pinned client version"
    );
    assert_eq!(
        decoded.provenance().tracker_commit,
        "4b5c98b994505976bace94f57b458306d223e7f2"
    );
    assert_eq!(decoded.provenance(), database().provenance());
    assert!(!decoded.classes().is_empty());
    assert!(!decoded.enums().is_empty());
}

#[test]
fn part_descends_from_base_part() {
    let database = database();
    assert_eq!(
        database
            .class("Part")
            .and_then(|class| class.superclass.as_deref()),
        Some("FormFactorPart")
    );
    assert!(database.is_a("Part", "BasePart"));
    assert!(database.is_a("Part", "Instance"));
    assert!(!database.is_a("BasePart", "Part"));
    assert!(!database.is_a("Part", "part"));
    let chain: Vec<&str> = database
        .inheritance_chain("Part")
        .map(|class| class.name.as_str())
        .collect();
    assert_eq!(
        chain,
        vec![
            "Part",
            "FormFactorPart",
            "BasePart",
            "PVInstance",
            "Instance",
            "Object"
        ]
    );
}

#[test]
fn anchored_is_a_bool_property() {
    let property = database()
        .property("BasePart", "Anchored")
        .expect("BasePart.Anchored exists");
    assert_eq!(
        property.value_type,
        PropertyValueType::Variant(VariantType::Bool)
    );
    assert!(!property.has_tag(rbx_reflection::PropertyTag::NotReplicated));
    assert_eq!(property.read_security, rbx_reflection::Security::None);
    // Inherited lookup reaches the same declaration.
    assert_eq!(
        database()
            .property("Part", "Anchored")
            .map(|found| found.name.as_str()),
        Some("Anchored")
    );
}

#[test]
fn material_enum_contains_plastic() {
    let database = database();
    assert_eq!(
        database
            .enum_item("Material", "Plastic")
            .map(|item| item.value),
        Some(256)
    );
    assert_eq!(
        database
            .enum_item_by_value("Material", 272)
            .map(|item| item.name.as_str()),
        Some("SmoothPlastic")
    );
    assert!(database.enum_item_by_value("Material", 257).is_none());
    let material = database.enum_by_name("Material").expect("Material enum");
    let values: Vec<u32> = material.items.iter().map(|item| item.value).collect();
    let mut sorted = values.clone();
    sorted.sort_unstable();
    assert_eq!(values, sorted);
}

#[test]
fn part_shape_default_is_block() {
    let value = database()
        .default_value("Part", "Shape")
        .expect("Part.Shape has a default");
    assert_eq!(value, Variant::Enum(EnumValue(1)));
    assert_eq!(
        database().default_value("Part", "Name"),
        Some(Variant::String("Part".to_owned()))
    );
}

#[test]
fn flags_and_aliases() {
    let database = database();
    assert!(database.is_creatable("Part"));
    assert!(!database.is_creatable("BasePart"));
    assert!(!database.is_creatable("Workspace"));
    assert!(database.is_service("Workspace"));
    assert!(!database.is_service("Part"));
    assert!(database.class("BasePart").is_some_and(|class| {
        class.has_tag(ClassTag::NotCreatable) && !class.has_tag(ClassTag::Service)
    }));
    assert!(
        database
            .class("Part")
            .is_some_and(|class| !class.has_tag(ClassTag::NotCreatable))
    );

    let size = database
        .serialized_form("BasePart", "size")
        .expect("BasePart.size is a serialized alias");
    assert_eq!(size.target, "Size");
    assert_eq!(
        size.conversion,
        rbx_reflection::SerializedConversion::Identity
    );
    let color = database
        .serialized_form("BasePart", "Color3uint8")
        .expect("BasePart.Color3uint8 is a serialized alias");
    assert_eq!(color.target, "Color");
    assert_eq!(
        color.conversion,
        rbx_reflection::SerializedConversion::Color3uint8ToColor3
    );
}

#[test]
fn unsupported_property_types_are_marked() {
    let property = database()
        .property("Tween", "TweenInfo")
        .expect("Tween.TweenInfo exists");
    match &property.value_type {
        PropertyValueType::Unsupported(unsupported) => {
            assert_eq!(unsupported.category, "DataType");
            assert_eq!(unsupported.name, "TweenInfo");
        }
        PropertyValueType::Variant(_) => panic!("TweenInfo has no VariantType mapping"),
    }
}

#[test]
fn asset_map_and_net_asset_ref_have_variant_mappings() {
    let map = database()
        .property("Terrain", "VoxelGridAssetContentMap")
        .expect("Terrain.VoxelGridAssetContentMap exists");
    assert!(matches!(
        &map.value_type,
        PropertyValueType::Variant(VariantType::AssetContentMap)
    ));
    let reference = database()
        .property("ProjectService", "ContentMap")
        .expect("ProjectService.ContentMap exists");
    assert!(matches!(
        &reference.value_type,
        PropertyValueType::Variant(VariantType::NetAssetRef)
    ));
}

#[test]
fn signatures_carry_parameter_optionality() {
    let function = database()
        .function("Instance", "FindFirstChild")
        .expect("Instance.FindFirstChild exists");
    assert_eq!(function.parameters.len(), 2);
    assert_eq!(function.parameters[0].name, "name");
    assert!(!function.parameters[0].optional);
    assert!(function.parameters[1].optional);
    assert_eq!(function.returns.len(), 1);
    assert_eq!(function.returns[0].category, "Class");
    assert_eq!(function.returns[0].name, "Instance");
}

#[test]
fn every_stored_default_converts_to_a_variant() {
    let database = database();
    for class in database.classes() {
        for default in &class.defaults {
            assert!(
                default.value.to_variant().is_some(),
                "default of {}.{} must convert",
                class.name,
                default.property
            );
        }
    }
}

#[test]
fn curated_physics_defaults_are_present() {
    let database = database();
    assert_eq!(
        database.default_value("Part", "CanCollide"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Part", "CanQuery"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Part", "CanTouch"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Part", "CollisionGroup"),
        Some(Variant::String("Default".to_owned()))
    );
    assert_eq!(
        database.default_value("Part", "Material"),
        Some(Variant::Enum(EnumValue(256)))
    );
    assert_eq!(
        database.default_value("Part", "Size"),
        Some(Variant::Vector3(rbx_variant::Vector3::new(4.0, 1.0, 2.0)))
    );
    assert_eq!(
        database.default_value("Weld", "Enabled"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database
            .default_source("Part", "Size")
            .map(|source| matches!(source, DefaultSource::Fixture { .. })),
        Some(true)
    );
    assert_eq!(
        database.default_source("BasePart", "CanCollide"),
        Some(&DefaultSource::CreatorDocs {
            page: "BasePart#CanCollide".to_owned(),
            revision: "8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa".to_owned(),
        })
    );
}

#[test]
fn curated_gui_and_object_defaults_are_present() {
    let database = database();
    assert_eq!(
        database.default_value("Frame", "Visible"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Frame", "ZIndex"),
        Some(Variant::Int32(1))
    );
    assert_eq!(
        database.default_value("Frame", "BorderSizePixel"),
        Some(Variant::Int32(1))
    );
    assert_eq!(
        database.default_value("Script", "Enabled"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Sound", "Volume"),
        Some(Variant::Float32(0.5))
    );
    assert_eq!(
        database.default_value("Lighting", "ClockTime"),
        Some(Variant::Float32(14.0))
    );
    assert_eq!(
        database.default_value("Camera", "FieldOfView"),
        Some(Variant::Float32(70.0))
    );
    assert_eq!(
        database
            .default_source("Frame", "Visible")
            .map(|source| matches!(source, DefaultSource::Fixture { .. })),
        Some(true)
    );
}

#[test]
fn corrupt_bytes_are_rejected() {
    assert!(ReflectionDatabase::decode(&[0xff; 3]).is_err());
}
