//! Tests for the serialized-tree / live-tree bridge.

use std::collections::BTreeMap;

use rbx_dom::{PermissiveClasses, ReflectionClasses};
use rbx_math::{
    BrickColor, CFrame, Color3, ColorSequence, ColorSequenceKeypoint, NumberRange, NumberSequence,
    NumberSequenceKeypoint, Rect, UDim, UDim2, Vector2, Vector3,
};
use rbx_variant::{
    Color3uint8, ContentId, Font, FontStyle, ProtectedString, Tags as TagList, UniqueId, Variant,
};

use super::*;

/// A non-zero referent.
fn reference(raw: u64) -> Ref {
    Ref::new(raw).expect("test referents are non-zero")
}

/// A detached serialized item with only a `Name`.
fn named_item(referent: Ref, class: &str, name: &str) -> Item {
    let mut properties = BTreeMap::new();
    properties.insert("Name".to_owned(), Variant::String(name.to_owned()));
    Item {
        referent,
        class: class.to_owned(),
        properties,
        children: Vec::new(),
        parent: None,
    }
}

/// Finds one imported instance by name.
fn find<'a>(report: &'a ImportReport, name: &str) -> &'a Instance {
    report
        .imported
        .iter()
        .find(|instance| instance.name() == name)
        .expect("the test imports an instance with this name")
}

fn attribute_blob(name: &str, type_id: u8, value: &[u8]) -> Vec<u8> {
    let mut blob = Vec::new();
    blob.extend_from_slice(&1u32.to_le_bytes());
    blob.extend_from_slice(&(name.len() as u32).to_le_bytes());
    blob.extend_from_slice(name.as_bytes());
    blob.push(type_id);
    blob.extend_from_slice(value);
    blob
}

/// Parses space-separated two-digit hexadecimal bytes.
fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).expect("two hexadecimal digits"))
        .collect()
}

#[test]
fn round_trips_nested_forest_with_refs_aliases_attributes_and_tags() {
    let a = reference(1);
    let c = reference(2);
    let b = reference(3);

    let tags = vec!["Enemy".to_owned(), "Boss".to_owned()];
    let mut attributes = Attributes::new();
    attributes.insert("Health".to_owned(), Variant::Float64(50.0));
    attributes.insert("Label".to_owned(), Variant::String("hi".to_owned()));
    attributes.insert(
        "Tint".to_owned(),
        Variant::Color3(Color3::new(0.25, 0.5, 0.75)),
    );

    let mut tree = Tree {
        roots: vec![a, b],
        ..Tree::default()
    };
    let mut a_item = named_item(a, "Part", "Brick");
    a_item.properties.insert(
        "size".to_owned(),
        Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)),
    );
    a_item.properties.insert(
        "Color3uint8".to_owned(),
        Variant::Color3uint8(Color3uint8 {
            r: 255,
            g: 128,
            b: 0,
        }),
    );
    a_item
        .properties
        .insert("Anchored".to_owned(), Variant::Bool(true));
    a_item.properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::BinaryString(
            attributes::encode_attributes(&attributes).expect("attributes encode"),
        ),
    );
    a_item.properties.insert(
        "Tags".to_owned(),
        Variant::SharedString(SharedString::new(attributes::encode_tags(&tags))),
    );
    a_item.children = vec![c];
    tree.items.insert(a, a_item);

    let mut c_item = named_item(c, "Folder", "Target");
    c_item.parent = Some(a);
    tree.items.insert(c, c_item);

    let mut b_item = named_item(b, "ObjectValue", "Link");
    b_item
        .properties
        .insert("Value".to_owned(), Variant::Ref(Some(c)));
    tree.items.insert(b, b_item);

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(report.roots.len(), 2);
    assert_eq!(report.imported.len(), 3);

    let brick = find(&report, "Brick");
    assert_eq!(brick.class_name(), "Part");
    assert_eq!(
        brick.get_property("Size"),
        Some(Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)))
    );
    assert_eq!(
        brick.get_property("Color"),
        Some(Variant::Color3(Color3::from_rgb(255.0, 128.0, 0.0)))
    );
    assert_eq!(brick.get_property("size"), None);
    assert_eq!(brick.get_property("Color3uint8"), None);
    assert_eq!(brick.get_property("Anchored"), Some(Variant::Bool(true)));
    assert_eq!(brick.tags(), tags);
    assert_eq!(brick.get_attribute("Health"), Some(Variant::Float64(50.0)));
    assert_eq!(
        brick.get_attribute("Label"),
        Some(Variant::String("hi".to_owned()))
    );
    assert_eq!(
        brick.get_attribute("Tint"),
        Some(Variant::Color3(Color3::new(0.25, 0.5, 0.75)))
    );

    let target = find(&report, "Target");
    assert_eq!(
        find(&report, "Link").get_property("Value"),
        Some(Variant::Ref(Some(target.referent())))
    );

    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(round_trip, tree);
}

#[test]
fn semantic_blobs_are_normalized_to_their_stored_types() {
    let a = reference(1);
    let mut attributes = Attributes::new();
    attributes.insert("Enabled".to_owned(), Variant::Bool(true));
    attributes.insert("Weight".to_owned(), Variant::Float64(1.5));

    let mut tree = Tree {
        roots: vec![a],
        ..Tree::default()
    };
    let mut item = named_item(a, "Folder", "Blobs");
    item.properties.insert(
        "Tags".to_owned(),
        Variant::Tags(TagList(vec!["One".to_owned()])),
    );
    item.properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::Attributes(attributes.clone()),
    );
    tree.items.insert(a, item);

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let folder = find(&report, "Blobs");
    assert_eq!(folder.tags(), vec!["One".to_owned()]);
    assert_eq!(folder.get_attribute("Weight"), Some(Variant::Float64(1.5)));

    let round_trip = dom_to_tree(&report.roots).expect("export");
    let item = &round_trip.items[&reference(1)];
    assert_eq!(
        item.properties.get("Tags"),
        Some(&Variant::SharedString(SharedString::new(
            attributes::encode_tags(&["One".to_owned()])
        )))
    );
    assert_eq!(
        item.properties.get("AttributesSerialize"),
        Some(&Variant::BinaryString(
            attributes::encode_attributes(&attributes).expect("attributes encode")
        ))
    );
}

#[test]
fn non_archivable_subtree_is_skipped() {
    let a = reference(1);
    let hidden = reference(2);
    let hidden_child = reference(3);

    let mut tree = Tree {
        roots: vec![a],
        ..Tree::default()
    };
    let mut a_item = named_item(a, "ObjectValue", "Root");
    a_item
        .properties
        .insert("Value".to_owned(), Variant::Ref(Some(hidden_child)));
    a_item.children = vec![hidden];
    tree.items.insert(a, a_item);

    let mut hidden_item = named_item(hidden, "Folder", "Hidden");
    hidden_item
        .properties
        .insert("Archivable".to_owned(), Variant::Bool(false));
    hidden_item.children = vec![hidden_child];
    tree.items.insert(hidden, hidden_item);
    tree.items.insert(
        hidden_child,
        named_item(hidden_child, "Folder", "HiddenChild"),
    );

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert_eq!(report.imported.len(), 3);
    assert!(!find(&report, "Hidden").archivable());

    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(round_trip.roots, vec![reference(1)]);
    assert_eq!(round_trip.items.len(), 1);
    let item = &round_trip.items[&reference(1)];
    assert_eq!(item.children, Vec::<Ref>::new());
    assert_eq!(item.properties.get("Value"), Some(&Variant::Ref(None)));

    let hidden_instance = find(&report, "Hidden");
    let empty = dom_to_tree([hidden_instance]).expect("export");
    assert!(empty.roots.is_empty());
    assert!(empty.items.is_empty());
}

#[test]
fn references_outside_the_export_set_become_nil() {
    let dom = Dom::new(PermissiveClasses);
    let a = dom.new_instance("ObjectValue").expect("ObjectValue");
    a.set_name("Root").expect("name");
    let d = dom.new_instance("Folder").expect("Folder");

    a.set_property("Value", Variant::Ref(Some(d.referent())))
        .expect("ref");

    let mesh = dom.new_instance("MeshPart").expect("MeshPart");
    mesh.set_name("Mesh").expect("name");
    mesh.set_property(
        "MeshContent",
        Variant::Content(Content::Object(d.referent())),
    )
    .expect("content");

    let mut tree = Tree::default();
    let referent = reference(1);
    tree.roots = vec![referent];
    tree.items
        .insert(referent, named_item(referent, "ObjectValue", "Imported"));
    tree.items
        .get_mut(&referent)
        .expect("item")
        .properties
        .insert("Value".to_owned(), Variant::Ref(Some(reference(99))));
    let imported = tree_to_dom(&tree, &dom, None);
    assert_eq!(
        find(&imported, "Imported").get_property("Value"),
        Some(Variant::Ref(None))
    );

    let round_trip = dom_to_tree([&a]).expect("export");
    let item = &round_trip.items[&reference(1)];
    assert_eq!(item.properties.get("Value"), Some(&Variant::Ref(None)));

    let mesh_tree = dom_to_tree([&mesh]).expect("export");
    let item = &mesh_tree.items[&reference(1)];
    assert_eq!(
        item.properties.get("MeshContent"),
        Some(&Variant::Content(Content::None))
    );
}

#[test]
fn unknown_classes_are_kept_and_unknown_known_class_properties_are_skipped() {
    let probe = reference(1);
    let folder = reference(2);
    let mut tree = Tree {
        roots: vec![probe, folder],
        ..Tree::default()
    };
    let mut probe_item = named_item(probe, "FormatProbe", "Probe");
    probe_item
        .properties
        .insert("Mystery".to_owned(), Variant::String("opaque".to_owned()));
    tree.items.insert(probe, probe_item);
    let mut folder_item = named_item(folder, "Folder", "Known");
    folder_item
        .properties
        .insert("Mystery".to_owned(), Variant::Bool(true));
    tree.items.insert(folder, folder_item);

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.skipped.is_empty());
    assert_eq!(
        find(&report, "Probe").get_property("Mystery"),
        Some(Variant::String("opaque".to_owned()))
    );
    assert_eq!(find(&report, "Known").get_property("Mystery"), None);
    assert_eq!(
        report.notes,
        vec![ImportNote::UnknownProperty {
            referent: folder,
            class: "Folder".to_owned(),
            property: "Mystery".to_owned(),
        }]
    );

    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(
        round_trip.items[&reference(1)].properties.get("Mystery"),
        Some(&Variant::String("opaque".to_owned()))
    );
    assert_eq!(
        round_trip.items[&reference(2)].properties.get("Mystery"),
        None
    );

    let known = find(&report, "Known");
    known
        .set_property("Mystery", Variant::Bool(true))
        .expect("stored");
    let round_trip = dom_to_tree([known]).expect("export");
    assert_eq!(
        round_trip.items[&reference(1)].properties.get("Mystery"),
        None
    );
}

#[test]
fn malformed_blobs_are_preserved_verbatim() {
    let a = reference(1);
    let b = reference(2);
    let raw_tags = vec![0xFF, 0x00, 0x41];
    let raw_attributes = vec![1, 0, 0, 0, 5, 0, 0, 0];
    let mut unsupported = Attributes::new();
    unsupported.insert("bad name".to_owned(), Variant::Bool(true));

    let mut tree = Tree {
        roots: vec![a, b],
        ..Tree::default()
    };
    let mut a_item = named_item(a, "Folder", "BadBlobs");
    a_item
        .properties
        .insert("Tags".to_owned(), Variant::BinaryString(raw_tags.clone()));
    a_item.properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::BinaryString(raw_attributes.clone()),
    );
    tree.items.insert(a, a_item);
    let mut b_item = named_item(b, "Folder", "BadAttribute");
    b_item.properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::Attributes(unsupported.clone()),
    );
    tree.items.insert(b, b_item);

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.skipped.is_empty());
    let bad_blobs = find(&report, "BadBlobs");
    assert!(bad_blobs.tags().is_empty());
    assert!(bad_blobs.attributes().is_empty());
    assert_eq!(
        bad_blobs.get_property("Tags"),
        Some(Variant::BinaryString(raw_tags))
    );
    assert_eq!(find(&report, "BadAttribute").attributes(), BTreeMap::new());

    assert!(report.notes.iter().any(|note| matches!(
        note,
        ImportNote::MalformedBlob { referent, property }
            if *referent == a && property == "Tags"
    )));
    assert!(report.notes.iter().any(|note| matches!(
        note,
        ImportNote::MalformedBlob { referent, property }
            if *referent == a && property == "AttributesSerialize"
    )));
    assert!(report.notes.iter().any(|note| matches!(
        note,
        ImportNote::MalformedBlob { referent, property }
            if *referent == b && property == "AttributesSerialize"
    )));

    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(round_trip, tree);
}

#[test]
fn duplicate_missing_and_cyclic_items_do_not_panic() {
    let a = reference(1);
    let b = reference(2);
    let mut tree = Tree {
        roots: vec![a, a, reference(999)],
        ..Tree::default()
    };
    let mut a_item = named_item(a, "Folder", "A");
    a_item.children = vec![b, b, reference(999), a];
    tree.items.insert(a, a_item);
    let mut b_item = named_item(b, "Folder", "B");
    b_item.children = vec![a];
    tree.items.insert(b, b_item);

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert_eq!(report.imported.len(), 2);
    assert_eq!(report.roots.len(), 1);
    assert!(report.skipped.contains(&ImportSkip::MissingItem {
        referent: reference(999)
    }));
    assert!(
        report
            .skipped
            .contains(&ImportSkip::Duplicate { referent: a })
    );
    assert!(
        report
            .skipped
            .contains(&ImportSkip::Duplicate { referent: b })
    );
    assert_eq!(
        find(&report, "A").children(),
        vec![find(&report, "B").clone()]
    );
}

#[test]
fn services_are_created_through_the_reflection_registry() {
    let workspace = reference(1);
    let folder = reference(2);
    let part = reference(3);
    let mut tree = Tree {
        roots: vec![workspace, part],
        ..Tree::default()
    };
    let mut workspace_item = named_item(workspace, "Workspace", "Workspace");
    workspace_item.children = vec![folder];
    tree.items.insert(workspace, workspace_item);
    tree.items
        .insert(folder, named_item(folder, "Folder", "Child"));
    tree.items.insert(part, named_item(part, "Part", "Thing"));

    let dom = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&tree, &dom, Some(&dom.root()));
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(report.roots.len(), 2);
    let workspace_instance = find(&report, "Workspace");
    assert_eq!(workspace_instance.class_name(), "Workspace");
    assert_eq!(workspace_instance.parent(), Some(dom.root()));
    assert_eq!(
        dom.root()
            .find_service("Workspace")
            .expect("service lookup"),
        Some(workspace_instance.clone())
    );
    assert_eq!(
        find(&report, "Child").parent(),
        Some(workspace_instance.clone())
    );
    assert_eq!(find(&report, "Thing").parent(), Some(dom.root()));

    let round_trip = dom_to_tree([workspace_instance]).expect("export");
    assert_eq!(round_trip.roots, vec![reference(1)]);
    assert_eq!(round_trip.items.len(), 2);
    assert_eq!(round_trip.items[&reference(1)].class, "Workspace");
    assert_eq!(round_trip.items[&reference(2)].parent, Some(reference(1)));
}

#[test]
fn importing_a_reused_service_replaces_its_tags_and_attributes() {
    let dom = Dom::new(ReflectionClasses::default());
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("service lookup")
        .expect("Workspace is a service");
    workspace.add_tag("Old").expect("tag");
    workspace
        .set_attribute("Stale", Variant::Bool(true))
        .expect("attribute");

    let mut fresh = Attributes::new();
    fresh.insert("Fresh".to_owned(), Variant::Float64(1.0));
    let a = reference(1);
    let mut item = named_item(a, "Workspace", "Workspace");
    item.properties.insert(
        "Tags".to_owned(),
        Variant::SharedString(SharedString::new(attributes::encode_tags(&[
            "New".to_owned()
        ]))),
    );
    item.properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::BinaryString(attributes::encode_attributes(&fresh).expect("encode")),
    );
    let tree = Tree {
        roots: vec![a],
        items: [(a, item)].into_iter().collect(),
        ..Tree::default()
    };

    let report = tree_to_dom(&tree, &dom, Some(&dom.root()));
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(workspace.tags(), vec!["New".to_owned()]);
    assert_eq!(workspace.get_attribute("Stale"), None);
    assert_eq!(
        workspace.get_attribute("Fresh"),
        Some(Variant::Float64(1.0))
    );
}

#[test]
fn imports_under_an_existing_parent_in_order() {
    let a = reference(1);
    let a_child = reference(2);
    let b = reference(3);
    let b_child = reference(4);
    let mut tree = Tree {
        roots: vec![a, b],
        ..Tree::default()
    };
    let mut a_item = named_item(a, "Folder", "A");
    a_item.children = vec![a_child];
    tree.items.insert(a, a_item);
    tree.items
        .insert(a_child, named_item(a_child, "Folder", "AChild"));
    let mut b_item = named_item(b, "Folder", "B");
    b_item.children = vec![b_child];
    tree.items.insert(b, b_item);
    tree.items
        .insert(b_child, named_item(b_child, "Folder", "BChild"));

    let dom = Dom::new(PermissiveClasses);
    let parent = dom.new_instance("Folder").expect("Folder");
    parent.set_name("Parent").expect("name");
    let report = tree_to_dom(&tree, &dom, Some(&parent));
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(
        report
            .roots
            .iter()
            .map(Instance::name)
            .collect::<Vec<String>>(),
        vec!["A".to_owned(), "B".to_owned()]
    );
    assert_eq!(
        parent
            .children()
            .iter()
            .map(Instance::name)
            .collect::<Vec<String>>(),
        vec!["A".to_owned(), "B".to_owned()]
    );
    assert_eq!(
        find(&report, "A")
            .children()
            .iter()
            .map(Instance::name)
            .collect::<Vec<String>>(),
        vec!["AChild".to_owned()]
    );
    assert_eq!(
        find(&report, "B")
            .children()
            .iter()
            .map(Instance::name)
            .collect::<Vec<String>>(),
        vec!["BChild".to_owned()]
    );
}

#[test]
fn serialized_alias_wins_when_both_forms_are_present() {
    let a = reference(1);
    let mut tree = Tree {
        roots: vec![a],
        ..Tree::default()
    };
    let mut item = named_item(a, "Part", "Part");
    item.properties.insert(
        "Size".to_owned(),
        Variant::Vector3(Vector3::new(1.0, 2.0, 3.0)),
    );
    item.properties.insert(
        "size".to_owned(),
        Variant::Vector3(Vector3::new(4.0, 5.0, 6.0)),
    );
    item.properties.insert(
        "Color".to_owned(),
        Variant::Color3(Color3::new(1.0, 0.0, 0.0)),
    );
    item.properties.insert(
        "Color3uint8".to_owned(),
        Variant::Color3uint8(Color3uint8 { r: 0, g: 255, b: 0 }),
    );
    tree.items.insert(a, item);

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let part = find(&report, "Part");
    assert_eq!(
        part.get_property("Size"),
        Some(Variant::Vector3(Vector3::new(4.0, 5.0, 6.0)))
    );
    assert_eq!(
        part.get_property("Color"),
        Some(Variant::Color3(Color3::from_rgb(0.0, 255.0, 0.0)))
    );

    let round_trip = dom_to_tree(&report.roots).expect("export");
    let properties = &round_trip.items[&reference(1)].properties;
    assert_eq!(
        properties.get("size"),
        Some(&Variant::Vector3(Vector3::new(4.0, 5.0, 6.0)))
    );
    assert_eq!(properties.get("Size"), None);
    assert_eq!(
        properties.get("Color3uint8"),
        Some(&Variant::Color3uint8(Color3uint8 { r: 0, g: 255, b: 0 }))
    );
    assert_eq!(properties.get("Color"), None);
}

#[test]
fn a_foreign_parent_is_rejected_without_touching_its_tree() {
    let foreign_dom = Dom::new(PermissiveClasses);
    let foreign_parent = foreign_dom.new_instance("Folder").expect("Folder");
    let a = reference(1);
    let tree = Tree {
        roots: vec![a],
        items: [(a, named_item(a, "Folder", "Root"))].into_iter().collect(),
        ..Tree::default()
    };

    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, Some(&foreign_parent));
    assert_eq!(report.roots.len(), 1);
    assert_eq!(report.roots[0].name(), "Root");
    assert_eq!(report.roots[0].parent(), None);
    assert!(foreign_parent.children().is_empty());
    assert!(report.notes.contains(&ImportNote::ForeignParent {
        parent: foreign_parent.referent(),
    }));
}

#[test]
fn reflection_backed_import_resolves_forward_references_and_maps_aliases() {
    let folder = reference(1);
    let part = reference(2);
    let link = reference(3);

    let mut tree = Tree {
        roots: vec![folder, link],
        ..Tree::default()
    };
    let mut folder_item = named_item(folder, "Folder", "Root");
    folder_item.children = vec![part];
    tree.items.insert(folder, folder_item);

    let mut part_item = named_item(part, "Part", "Brick");
    part_item.properties.insert(
        "size".to_owned(),
        Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)),
    );
    part_item.properties.insert(
        "Color3uint8".to_owned(),
        Variant::Color3uint8(Color3uint8 {
            r: 255,
            g: 128,
            b: 0,
        }),
    );
    part_item
        .properties
        .insert("Anchored".to_owned(), Variant::Bool(true));
    part_item.properties.insert(
        "Tags".to_owned(),
        Variant::SharedString(SharedString::new(attributes::encode_tags(&[
            "Enemy".to_owned()
        ]))),
    );
    let mut attributes = Attributes::new();
    attributes.insert("Health".to_owned(), Variant::Float64(50.0));
    part_item.properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::BinaryString(attributes::encode_attributes(&attributes).expect("encode")),
    );
    tree.items.insert(part, part_item);

    let mut link_item = named_item(link, "ObjectValue", "Link");
    link_item
        .properties
        .insert("Value".to_owned(), Variant::Ref(Some(part)));
    tree.items.insert(link, link_item);

    let dom = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert!(report.notes.is_empty(), "{:?}", report.notes);

    let brick = find(&report, "Brick");
    assert_eq!(
        brick.get_property("Size"),
        Some(Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)))
    );
    assert_eq!(
        brick.get_property("Color"),
        Some(Variant::Color3(Color3::from_rgb(255.0, 128.0, 0.0)))
    );
    assert_eq!(brick.get_property("Anchored"), Some(Variant::Bool(true)));
    assert_eq!(brick.tags(), vec!["Enemy".to_owned()]);
    assert_eq!(brick.get_attribute("Health"), Some(Variant::Float64(50.0)));
    assert_eq!(
        find(&report, "Link").get_property("Value"),
        Some(Variant::Ref(Some(brick.referent())))
    );

    let round_trip = dom_to_tree(&report.roots).expect("export");
    let brick_item = &round_trip.items[&reference(2)];
    assert_eq!(
        brick_item.properties.get("size"),
        Some(&Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)))
    );
    assert_eq!(
        brick_item.properties.get("Color3uint8"),
        Some(&Variant::Color3uint8(Color3uint8 {
            r: 255,
            g: 128,
            b: 0
        }))
    );
    assert_eq!(
        brick_item.properties.get("Tags"),
        Some(&Variant::SharedString(SharedString::new(
            attributes::encode_tags(&["Enemy".to_owned()])
        )))
    );
    assert_eq!(
        round_trip.items[&reference(3)].properties.get("Value"),
        Some(&Variant::Ref(Some(reference(2))))
    );
}

#[test]
fn reflection_backed_trees_preserve_malformed_blobs_through_loader_writes() {
    let folder = reference(1);
    let mut tree = Tree {
        roots: vec![folder],
        ..Tree::default()
    };
    let mut item = named_item(folder, "Folder", "Blob");
    item.properties
        .insert("Tags".to_owned(), Variant::BinaryString(vec![0xFF]));
    tree.items.insert(folder, item);

    let dom = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.skipped.is_empty());
    assert!(report.notes.iter().any(|note| matches!(
        note,
        ImportNote::MalformedBlob { referent, property }
            if *referent == folder && property == "Tags"
    )));
    assert!(
        !report
            .notes
            .iter()
            .any(|note| matches!(note, ImportNote::PropertyRejected { .. }))
    );
    assert!(find(&report, "Blob").tags().is_empty());

    // The XML reader supplies a `BinaryString`; the load-mode write
    // normalises the carrier to the reflected `SharedString` without
    // changing the bytes.
    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(
        round_trip.items[&reference(1)].properties.get("Tags"),
        Some(&Variant::SharedString(SharedString::new(vec![0xFF])))
    );
}

#[test]
fn non_default_hidden_values_round_trip_through_load_writes() {
    let dom = Dom::new(ReflectionClasses::default());
    let folder = dom.new_instance("Folder").expect("Folder");
    folder.set_name("Hidden").expect("name");
    folder
        .load_property("SerializedOverrides", Variant::BinaryString(vec![1, 2, 3]))
        .expect("SerializedOverrides");
    folder
        .load_property(
            "HistoryId",
            Variant::UniqueId(UniqueId {
                index: 9,
                time: 7,
                random: 5,
            }),
        )
        .expect("HistoryId");

    let tree = dom_to_tree([&folder]).expect("export");
    let item = &tree.items[&reference(1)];
    // Creation defaults are not serialized data.
    assert_eq!(item.properties.get("Tags"), None);
    assert_eq!(item.properties.get("AttributesSerialize"), None);
    assert_eq!(
        item.properties.get("SerializedOverrides"),
        Some(&Variant::BinaryString(vec![1, 2, 3]))
    );
    assert_eq!(
        item.properties.get("HistoryId"),
        Some(&Variant::UniqueId(UniqueId {
            index: 9,
            time: 7,
            random: 5
        }))
    );

    let second = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&tree, &second, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let restored = find(&report, "Hidden");
    // Hidden properties are not script-readable, but the stored map has them.
    assert_eq!(restored.get_property("SerializedOverrides"), None);
    assert_eq!(
        restored.properties().get("SerializedOverrides"),
        Some(&Variant::BinaryString(vec![1, 2, 3]))
    );
    assert_eq!(
        restored.properties().get("HistoryId"),
        Some(&Variant::UniqueId(UniqueId {
            index: 9,
            time: 7,
            random: 5
        }))
    );

    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(round_trip, tree);
}

#[test]
fn exporting_roots_from_different_trees_is_a_typed_error() {
    let first = Dom::new(PermissiveClasses);
    let a = first.new_instance("Folder").expect("Folder");
    let second = Dom::new(PermissiveClasses);
    let b = second.new_instance("Folder").expect("Folder");

    let error = dom_to_tree([&a, &b]).expect_err("mixed trees must fail");
    assert_eq!(
        error,
        ExportError::MixedTrees {
            first: a.dom_identity(),
            second: b.dom_identity(),
        }
    );
    assert_eq!(
        error.to_string(),
        "the exported roots belong to different instance trees"
    );

    // Duplicates and clones from one tree are not mixed.
    let tree = dom_to_tree([&a, &a.clone()]).expect("same tree");
    assert_eq!(tree.roots.len(), 1);
}

#[test]
fn binary_string_family_values_are_rewrapped_in_their_declared_carriers() {
    let script = reference(1);
    let decal = reference(2);
    let folder = reference(3);
    let mut tree = Tree {
        roots: vec![script, decal, folder],
        ..Tree::default()
    };
    let mut script_item = named_item(script, "Script", "Hello");
    script_item.properties.insert(
        "Source".to_owned(),
        Variant::String("print(\"hi\")".to_owned()),
    );
    tree.items.insert(script, script_item);
    let mut decal_item = named_item(decal, "Decal", "Face");
    decal_item.properties.insert(
        "Texture".to_owned(),
        Variant::String("rbxassetid://1".to_owned()),
    );
    tree.items.insert(decal, decal_item);
    let mut folder_item = named_item(folder, "Folder", "Overrides");
    folder_item.properties.insert(
        "SerializedOverrides".to_owned(),
        Variant::String("overrides".to_owned()),
    );
    tree.items.insert(folder, folder_item);

    let dom = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&tree, &dom, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(
        find(&report, "Hello").get_property("Source"),
        Some(Variant::ProtectedString(ProtectedString(
            "print(\"hi\")".to_owned()
        )))
    );
    assert_eq!(
        find(&report, "Face").get_property("Texture"),
        Some(Variant::ContentId(ContentId("rbxassetid://1".to_owned())))
    );
    assert_eq!(
        find(&report, "Overrides")
            .properties()
            .get("SerializedOverrides"),
        Some(&Variant::BinaryString(b"overrides".to_vec()))
    );
}

/// A reflection-backed demo forest: a Folder with a Part child and an
/// `ObjectValue` that references the Folder.
fn demo_dom() -> (Dom, Instance, Instance) {
    let dom = Dom::new(ReflectionClasses::default());
    let root = dom.new_instance("Folder").expect("Folder");
    root.set_name("Root").expect("name");
    let brick = dom
        .new_instance_with_parent("Part", Some(&root))
        .expect("Part");
    brick.set_name("Brick").expect("name");
    brick
        .set_property("Size", Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)))
        .expect("Size");
    brick
        .set_property(
            "Color",
            Variant::Color3(Color3::from_rgb(255.0, 128.0, 0.0)),
        )
        .expect("Color");
    brick
        .set_property("Anchored", Variant::Bool(true))
        .expect("Anchored");
    brick.add_tag("Enemy").expect("tag");
    brick.add_tag("Boss").expect("tag");
    brick
        .set_attribute("Health", Variant::Float64(50.0))
        .expect("attribute");
    brick
        .set_attribute("Label", Variant::String("hi".to_owned()))
        .expect("attribute");
    brick
        .load_property("SerializedOverrides", Variant::BinaryString(vec![1, 2, 3]))
        .expect("SerializedOverrides");
    brick
        .load_property(
            "HistoryId",
            Variant::UniqueId(UniqueId {
                index: 5,
                time: 100,
                random: 42,
            }),
        )
        .expect("HistoryId");

    let script = dom
        .new_instance_with_parent("Script", Some(&root))
        .expect("Script");
    script.set_name("Hello").expect("name");
    script
        .set_property(
            "Source",
            Variant::ProtectedString(ProtectedString("print(\"hi\")".to_owned())),
        )
        .expect("Source");

    let link = dom.new_instance("ObjectValue").expect("ObjectValue");
    link.set_name("Link").expect("name");
    link.set_property("Value", Variant::Ref(Some(root.referent())))
        .expect("Value");
    (dom, root, link)
}

#[test]
fn dom_tree_xml_tree_dom_round_trip() {
    let (_dom, root, link) = demo_dom();
    let tree = dom_to_tree([&root, &link]).expect("export");

    let mut document = Vec::new();
    crate::xml::write(&tree, &mut document).expect("XML write");
    let text = String::from_utf8(document.clone()).expect("UTF-8 XML");
    assert!(text.contains("<BinaryString name=\"Tags\">RW5lbXkAQm9zcw==</BinaryString>"));
    assert!(!text.contains("<SharedString name=\"Tags\">"));
    let parsed = crate::xml::read(&document).expect("XML read");

    let second = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&parsed, &second, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(
        find(&report, "Hello").get_property("Source"),
        Some(Variant::ProtectedString(ProtectedString(
            "print(\"hi\")".to_owned()
        )))
    );
    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(round_trip, tree);
}

#[test]
fn dom_tree_binary_tree_dom_round_trip() {
    let (_dom, root, link) = demo_dom();
    let tree = dom_to_tree([&root, &link]).expect("export");

    let mut document = Vec::new();
    crate::binary::write(&tree, &mut document).expect("binary write");
    let parsed = crate::binary::read(&document).expect("binary read");

    let second = Dom::new(ReflectionClasses::default());
    let report = tree_to_dom(&parsed, &second, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    // The binary reader yields a `String` for wire type 0x01; the bridge
    // rewraps it in the declared `ProtectedString` carrier.
    assert_eq!(
        find(&report, "Hello").get_property("Source"),
        Some(Variant::ProtectedString(ProtectedString(
            "print(\"hi\")".to_owned()
        )))
    );
    let round_trip = dom_to_tree(&report.roots).expect("export");
    assert_eq!(round_trip, tree);
}

#[test]
fn spec_attribute_and_tag_vectors_decode() {
    assert_eq!(
        attributes::decode_attributes(&hex("00 00 00 00")),
        Ok(Attributes::new())
    );

    let mut expected = Attributes::new();
    expected.insert("On".to_owned(), Variant::Bool(true));
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 02 00 00 00 4F 6E 03 01")),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert("N".to_owned(), Variant::Float64(1.5));
    assert_eq!(
        attributes::decode_attributes(&hex(
            "01 00 00 00 01 00 00 00 4E 06 00 00 00 00 00 00 F8 3F"
        )),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert("S".to_owned(), Variant::String("hi".to_owned()));
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 01 00 00 00 53 02 02 00 00 00 68 69")),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert(
        "U".to_owned(),
        Variant::UDim(UDim {
            scale: 0.5,
            offset: -100,
        }),
    );
    assert_eq!(
        attributes::decode_attributes(&hex(
            "01 00 00 00 01 00 00 00 55 09 00 00 00 3F 9C FF FF FF"
        )),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert(
        "V".to_owned(),
        Variant::Vector3(Vector3::new(1.0, 2.0, 3.0)),
    );
    assert_eq!(
        attributes::decode_attributes(&hex(
            "01 00 00 00 01 00 00 00 56 11 00 00 80 3F 00 00 00 40 00 00 40 40"
        )),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert("C".to_owned(), Variant::CFrame(CFrame::new(1.0, 2.0, 3.0)));
    assert_eq!(
        attributes::decode_attributes(&hex(
            "01 00 00 00 01 00 00 00 43 14 00 00 80 3F 00 00 00 40 00 00 40 40 02"
        )),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert(
        "B".to_owned(),
        Variant::BrickColor(BrickColor::from_number(194)),
    );
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 01 00 00 00 42 0E C2 00 00 00")),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert("A".to_owned(), Variant::Bool(false));
    expected.insert("B".to_owned(), Variant::Float64(-2.5));
    assert_eq!(
        attributes::decode_attributes(&hex("02 00 00 00 \
             01 00 00 00 41 03 00 \
             01 00 00 00 42 06 00 00 00 00 00 00 04 C0")),
        Ok(expected)
    );

    let mut expected = Attributes::new();
    expected.insert(
        "N".to_owned(),
        Variant::NumberSequence(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new_with_envelope(0.0, 0.0, 0.0).expect("keypoint"),
                NumberSequenceKeypoint::new_with_envelope(1.0, 2.0, 0.25).expect("keypoint"),
            ])
            .expect("sequence"),
        ),
    );
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 \
             01 00 00 00 4E \
             17 \
             02 00 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 \
             00 00 80 3E 00 00 80 3F 00 00 00 40")),
        Ok(expected)
    );

    assert_eq!(
        attributes::decode_tags(&hex("41 00 42")),
        Ok(vec!["A".to_owned(), "B".to_owned()])
    );
    assert_eq!(
        attributes::decode_tags(&hex("41 00 00 42 00")),
        Ok(vec!["A".to_owned(), "B".to_owned()])
    );
    assert_eq!(attributes::decode_tags(&[]), Ok(Vec::new()));

    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00")),
        Err(attributes::AttributeError::Truncated)
    );
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 01 00 00 00 41 02 05 00 00 00 68")),
        Err(attributes::AttributeError::Truncated)
    );
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 01 00 00 00 41 01 00")),
        Err(attributes::AttributeError::UnexpectedType(0x01))
    );
    assert_eq!(
        attributes::decode_attributes(&hex("01 00 00 00 01 00 00 00 41 03 00 00")),
        Err(attributes::AttributeError::TrailingBytes)
    );
    assert_eq!(
        attributes::decode_attributes(&hex("02 00 00 00 \
             02 00 00 00 4F 6E 03 01 \
             02 00 00 00 4F 6E 03 01")),
        Err(attributes::AttributeError::DuplicateName)
    );
    assert_eq!(
        attributes::decode_tags(&hex("41 FF")),
        Err(attributes::AttributeError::InvalidUtf8)
    );
}

#[test]
fn metadata_and_nested_root_deduplication() {
    let dom = Dom::new(PermissiveClasses);
    let parent = dom.new_instance("Folder").expect("Folder");
    parent.set_name("Parent").expect("name");
    let child = dom
        .new_instance_with_parent("Folder", Some(&parent))
        .expect("child");
    child.set_name("Child").expect("name");

    let mut metadata = BTreeMap::new();
    metadata.insert("ExplicitAutoJoints".to_owned(), "true".to_owned());
    let tree = dom_to_tree_with_metadata([&parent, &child], metadata.clone()).expect("export");
    assert_eq!(tree.metadata, metadata);
    assert_eq!(tree.roots, vec![reference(1)]);
    assert_eq!(tree.items.len(), 2);
    assert_eq!(tree.items[&reference(1)].children, vec![reference(2)]);
    assert_eq!(tree.items[&reference(2)].parent, Some(reference(1)));
}

#[test]
fn color_channels_round_trip_through_packed_bytes() {
    for byte in 0..=255u8 {
        let packed = Color3uint8 {
            r: byte,
            g: byte,
            b: byte,
        };
        assert_eq!(
            packed_from_color3(color3_from_packed(packed)),
            packed,
            "channel {byte}"
        );
    }
    assert_eq!(
        packed_from_color3(Color3::new(-1.0, 2.0, f32::NAN)),
        Color3uint8 { r: 0, g: 255, b: 0 }
    );
}

#[test]
fn attribute_blob_reads_the_public_vectors() {
    let udim = attribute_blob("U", 0x09, &[0x00, 0x00, 0xF6, 0x42, 0xC8, 0x01, 0x00, 0x00]);
    let mut expected = Attributes::new();
    expected.insert(
        "U".to_owned(),
        Variant::UDim(UDim {
            scale: 123.0,
            offset: 456,
        }),
    );
    assert_eq!(attributes::decode_attributes(&udim), Ok(expected));

    let udim2 = attribute_blob(
        "U",
        0x0A,
        &[
            0x00, 0x00, 0x80, 0x3F, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x40, 0x04, 0x00,
            0x00, 0x00,
        ],
    );
    let mut expected = Attributes::new();
    expected.insert(
        "U".to_owned(),
        Variant::UDim2(UDim2::new(1.0, 2.0, 3.0, 4.0)),
    );
    assert_eq!(attributes::decode_attributes(&udim2), Ok(expected));

    let vector2 = attribute_blob("V", 0x10, &[0x00, 0x00, 0x20, 0x41, 0x00, 0x00, 0xA0, 0x41]);
    let mut expected = Attributes::new();
    expected.insert("V".to_owned(), Variant::Vector2(Vector2::new(10.0, 20.0)));
    assert_eq!(attributes::decode_attributes(&vector2), Ok(expected));

    let vector3 = attribute_blob(
        "V",
        0x11,
        &[
            0x00, 0x00, 0x20, 0x41, 0x00, 0x00, 0xA0, 0x41, 0x00, 0x00, 0xF0, 0x41,
        ],
    );
    let mut expected = Attributes::new();
    expected.insert(
        "V".to_owned(),
        Variant::Vector3(Vector3::new(10.0, 20.0, 30.0)),
    );
    assert_eq!(attributes::decode_attributes(&vector3), Ok(expected));

    let identity = attribute_blob(
        "C",
        0x14,
        &[
            0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x40, 0x40, 0x02,
        ],
    );
    let mut expected = Attributes::new();
    expected.insert("C".to_owned(), Variant::CFrame(CFrame::new(1.0, 2.0, 3.0)));
    assert_eq!(attributes::decode_attributes(&identity), Ok(expected));

    let diagonal = f32::from_bits(0x3F35_04F3);
    let rotated = attribute_blob(
        "C",
        0x14,
        &[
            0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x40, 0x40, 0x00, 0xF3,
            0x04, 0x35, 0x3F, 0x00, 0x00, 0x00, 0x00, 0xF3, 0x04, 0x35, 0x3F, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x00, 0xF3, 0x04, 0x35, 0xBF, 0x00,
            0x00, 0x00, 0x00, 0xF3, 0x04, 0x35, 0x3F,
        ],
    );
    let mut expected = Attributes::new();
    expected.insert(
        "C".to_owned(),
        Variant::CFrame(CFrame::from_components(
            1.0, 2.0, 3.0, diagonal, 0.0, diagonal, 0.0, 1.0, 0.0, -diagonal, 0.0, diagonal,
        )),
    );
    assert_eq!(attributes::decode_attributes(&rotated), Ok(expected));

    let numbers = attribute_blob(
        "N",
        0x17,
        &[
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3F, 0x00, 0x00, 0x80, 0x3F,
            0x00, 0x00, 0x00, 0x3F, 0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x80, 0x3F,
        ],
    );
    let mut expected = Attributes::new();
    expected.insert(
        "N".to_owned(),
        Variant::NumberSequence(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new_with_envelope(0.0, 0.0, 0.0).expect("keypoint"),
                NumberSequenceKeypoint::new_with_envelope(0.5, 1.0, 0.0).expect("keypoint"),
                NumberSequenceKeypoint::new_with_envelope(1.0, 1.0, 0.5).expect("keypoint"),
            ])
            .expect("sequence"),
        ),
    );
    assert_eq!(attributes::decode_attributes(&numbers), Ok(expected));

    let mut font_bytes = Vec::new();
    font_bytes.extend_from_slice(&400u16.to_le_bytes());
    font_bytes.push(0);
    font_bytes.extend_from_slice(&44u32.to_le_bytes());
    font_bytes.extend_from_slice(b"rbxasset://fonts/families/SourceSansPro.json");
    font_bytes.extend_from_slice(&42u32.to_le_bytes());
    font_bytes.extend_from_slice(b"rbxasset://fonts/SourceSansPro-Regular.ttf");
    let font = attribute_blob("F", 0x21, &font_bytes);
    let mut expected = Attributes::new();
    expected.insert(
        "F".to_owned(),
        Variant::Font(Font {
            family: "rbxasset://fonts/families/SourceSansPro.json".to_owned(),
            weight: 400,
            style: FontStyle::Normal,
            cached_face_id: Some("rbxasset://fonts/SourceSansPro-Regular.ttf".to_owned()),
        }),
    );
    assert_eq!(attributes::decode_attributes(&font), Ok(expected));
}

#[test]
fn attribute_blob_round_trips_every_live_type() {
    let mut attributes = Attributes::new();
    attributes.insert("Bool".to_owned(), Variant::Bool(true));
    attributes.insert("Number".to_owned(), Variant::Float64(-1.25));
    attributes.insert("String".to_owned(), Variant::String("text".to_owned()));
    attributes.insert(
        "UDim".to_owned(),
        Variant::UDim(UDim {
            scale: 0.5,
            offset: -3,
        }),
    );
    attributes.insert(
        "UDim2".to_owned(),
        Variant::UDim2(UDim2::new(0.25, 4.0, 0.75, -5.0)),
    );
    attributes.insert(
        "BrickColor".to_owned(),
        Variant::BrickColor(BrickColor::from_number(194)),
    );
    attributes.insert(
        "Color3".to_owned(),
        Variant::Color3(Color3::new(0.1, 0.2, 0.3)),
    );
    attributes.insert(
        "Vector2".to_owned(),
        Variant::Vector2(Vector2::new(1.5, -2.5)),
    );
    attributes.insert(
        "Vector3".to_owned(),
        Variant::Vector3(Vector3::new(1.5, -2.5, 3.5)),
    );
    attributes.insert(
        "CFrame".to_owned(),
        Variant::CFrame(CFrame::new(4.0, 5.0, 6.0)),
    );
    attributes.insert(
        "NumberSequence".to_owned(),
        Variant::NumberSequence(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new_with_envelope(0.0, 1.0, 0.0).expect("keypoint"),
                NumberSequenceKeypoint::new_with_envelope(1.0, 2.0, 0.25).expect("keypoint"),
            ])
            .expect("sequence"),
        ),
    );
    attributes.insert(
        "ColorSequence".to_owned(),
        Variant::ColorSequence(
            ColorSequence::from_keypoints(vec![
                ColorSequenceKeypoint::new(0.0, Color3::new(0.0, 0.0, 0.0)).expect("keypoint"),
                ColorSequenceKeypoint::new(1.0, Color3::new(1.0, 1.0, 1.0)).expect("keypoint"),
            ])
            .expect("sequence"),
        ),
    );
    attributes.insert(
        "NumberRange".to_owned(),
        Variant::NumberRange(NumberRange::try_new(0.25, 0.75).expect("range")),
    );
    attributes.insert(
        "Rect".to_owned(),
        Variant::Rect(Rect::new(Vector2::new(1.0, 2.0), Vector2::new(3.0, 4.0))),
    );
    attributes.insert(
        "Font".to_owned(),
        Variant::Font(Font {
            family: "rbxasset://fonts/families/Arial.json".to_owned(),
            weight: 700,
            style: FontStyle::Italic,
            cached_face_id: None,
        }),
    );

    let encoded = attributes::encode_attributes(&attributes).expect("encode");
    let decoded = attributes::decode_attributes(&encoded).expect("decode");
    assert_eq!(decoded, attributes);
}

#[test]
fn cframe_attribute_uses_the_shared_special_rotation_table() {
    let matrix = rotations::matrix(0x20).expect("rotation");
    let frame = CFrame::from_components(
        -1.0, 2.0, 0.5, matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5],
        matrix[6], matrix[7], matrix[8],
    );
    let mut attributes = Attributes::new();
    attributes.insert("C".to_owned(), Variant::CFrame(frame));
    let encoded = attributes::encode_attributes(&attributes).expect("encode");
    let value_offset = 4 + 4 + 1 + 1; // count, name length, name, type
    assert_eq!(encoded[value_offset + 12], 0x20);
    assert_eq!(encoded.len(), value_offset + 13);
    assert_eq!(attributes::decode_attributes(&encoded), Ok(attributes));

    let arbitrary =
        CFrame::from_components(0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0);
    let mut attributes = Attributes::new();
    attributes.insert("C".to_owned(), Variant::CFrame(arbitrary));
    let encoded = attributes::encode_attributes(&attributes).expect("encode");
    assert_eq!(encoded[value_offset + 12], 0);
    assert_eq!(attributes::decode_attributes(&encoded), Ok(attributes));
}

#[test]
fn attribute_blob_rejects_malformed_input() {
    assert_eq!(
        attributes::decode_attributes(&[]),
        Err(attributes::AttributeError::Truncated)
    );
    assert_eq!(
        attributes::decode_attributes(&[2, 0, 0, 0]),
        Err(attributes::AttributeError::Truncated)
    );

    let mut trailing = attribute_blob("B", 0x03, &[1]);
    trailing.push(0);
    assert_eq!(
        attributes::decode_attributes(&trailing),
        Err(attributes::AttributeError::TrailingBytes)
    );

    let unknown = attribute_blob("B", 0x01, &[]);
    assert_eq!(
        attributes::decode_attributes(&unknown),
        Err(attributes::AttributeError::UnexpectedType(0x01))
    );

    let mut duplicate = attribute_blob("B", 0x03, &[1]);
    let second = attribute_blob("B", 0x03, &[0]);
    duplicate[0] = 2;
    duplicate.extend_from_slice(&second[4..]);
    assert_eq!(
        attributes::decode_attributes(&duplicate),
        Err(attributes::AttributeError::DuplicateName)
    );

    let mut inverted_range = Vec::new();
    inverted_range.extend_from_slice(&1u32.to_le_bytes());
    inverted_range.extend_from_slice(&1u32.to_le_bytes());
    inverted_range.push(b'R');
    inverted_range.push(0x1B);
    inverted_range.extend_from_slice(&1.0f32.to_le_bytes());
    inverted_range.extend_from_slice(&0.0f32.to_le_bytes());
    assert_eq!(
        attributes::decode_attributes(&inverted_range),
        Err(attributes::AttributeError::InvalidValue)
    );

    let invalid_utf8 = attribute_blob("N", 0x02, &[1, 0, 0, 0, 0xFF]);
    assert_eq!(
        attributes::decode_attributes(&invalid_utf8),
        Err(attributes::AttributeError::InvalidUtf8)
    );
}

#[test]
fn tags_round_trip_and_reject_invalid_utf8() {
    assert_eq!(
        attributes::decode_tags(b"ez\0pz"),
        Ok(vec!["ez".to_owned(), "pz".to_owned()])
    );
    assert_eq!(
        attributes::encode_tags(&["ez".to_owned(), "pz".to_owned()]),
        b"ez\0pz".to_vec()
    );
    assert_eq!(attributes::decode_tags(b""), Ok(Vec::new()));
    assert_eq!(attributes::decode_tags(b"\0\0"), Ok(Vec::new()));
    assert_eq!(
        attributes::decode_tags(&[0xFF]),
        Err(attributes::AttributeError::InvalidUtf8)
    );
}

#[test]
fn export_writes_name_and_omits_default_archivable() {
    let dom = Dom::new(PermissiveClasses);
    let folder = dom.new_instance("Folder").expect("Folder");
    folder.set_name("Folder").expect("name");
    folder
        .set_property("Archivable", Variant::Bool(true))
        .expect("archivable");

    let tree = dom_to_tree([&folder]).expect("export");
    assert_eq!(tree.items[&reference(1)].properties.get("Archivable"), None);
    assert_eq!(
        tree.items[&reference(1)].properties.get("Name"),
        Some(&Variant::String("Folder".to_owned()))
    );
}

#[test]
fn referent_map_translates_serialized_ids_and_cross_references() {
    // The serialized root id deliberately looks like the DataModel's live
    // root, and the child's looks like a live id the importer will allocate.
    let root_ref = reference(1);
    let child_ref = reference(2);
    let link_ref = reference(3);

    let mut tree = Tree {
        roots: vec![root_ref, link_ref],
        ..Tree::default()
    };
    let mut root = named_item(root_ref, "Folder", "Root");
    root.children = vec![child_ref];
    tree.items.insert(root_ref, root);
    let mut child = named_item(child_ref, "Part", "Child");
    child.parent = Some(root_ref);
    tree.items.insert(child_ref, child);
    let mut link = named_item(link_ref, "ObjectValue", "Link");
    link.properties
        .insert("Value".to_owned(), Variant::Ref(Some(child_ref)));
    tree.items.insert(link_ref, link);

    let dom = Dom::new(PermissiveClasses);
    let data_model = dom.root().referent();
    let (report, refs) = tree_to_dom_with_refs(&tree, &dom, None);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(refs.len(), 3);

    let live_root = refs[&root_ref];
    assert_ne!(
        live_root, data_model,
        "serialized Ref(1) is not the DataModel"
    );
    assert_eq!(dom.instance(live_root).expect("Root").name(), "Root");
    let live_child = refs[&child_ref];
    assert_eq!(dom.instance(live_child).expect("Child").name(), "Child");

    let live_link = refs[&link_ref];
    assert_eq!(
        dom.instance(live_link).expect("Link").get_property("Value"),
        Some(Variant::Ref(Some(live_child))),
        "a serialized cross-reference is remapped to the live referent"
    );
}

#[test]
fn referent_map_omits_a_skipped_class() {
    let kept_ref = reference(1);
    let child_ref = reference(2);
    let skipped_ref = reference(3);

    let mut tree = Tree {
        roots: vec![kept_ref, skipped_ref],
        ..Tree::default()
    };
    let mut kept = named_item(kept_ref, "Folder", "Kept");
    kept.children = vec![child_ref];
    tree.items.insert(kept_ref, kept);
    let mut child = named_item(child_ref, "Part", "Child");
    child.parent = Some(kept_ref);
    tree.items.insert(child_ref, child);
    tree.items.insert(
        skipped_ref,
        named_item(skipped_ref, "Unobtainium", "Dropped"),
    );

    let dom = Dom::with_reflection();
    let (report, refs) = tree_to_dom_with_refs(&tree, &dom, Some(&dom.root()));
    assert!(
        report.skipped.iter().any(|skip| matches!(
            skip,
            ImportSkip::Class { class, .. } if class == "Unobtainium"
        )),
        "{:?}",
        report.skipped
    );
    assert!(!refs.contains_key(&skipped_ref));
    assert!(refs.contains_key(&kept_ref));
    assert!(refs.contains_key(&child_ref));
}

#[test]
fn plain_tree_to_dom_still_returns_only_the_report() {
    let referent = reference(1);
    let mut tree = Tree {
        roots: vec![referent],
        ..Tree::default()
    };
    tree.items
        .insert(referent, named_item(referent, "Folder", "Only"));
    let dom = Dom::new(PermissiveClasses);
    let report = tree_to_dom(&tree, &dom, None);
    assert_eq!(report.imported.len(), 1);
    assert!(report.skipped.is_empty());
}
