//! Serializing a [`Tree`] into the binary container.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;

use rbx_variant::{Content, Ref, SharedString, Variant};

use super::chunk::{END_NAME, END_PAYLOAD, write_chunk, write_file_header};
use super::error::BinaryError;
use super::value::{binary_referent, binary_type_id, encode_values, types};
use crate::Tree;

/// Writes a binary place or model file.
///
/// The writer validates the tree first: every item must be reachable from
/// [`Tree::roots`] exactly once, parent and child links must agree, and every
/// value must have a binary encoding. Class and property order is
/// deterministic: class IDs follow first use in depth-first post-order and
/// property names are sorted.
pub fn write(tree: &Tree, writer: &mut impl Write) -> Result<(), BinaryError> {
    let order = post_order(tree)?;
    validate_property_references(tree)?;
    let class_groups = group_by_class(tree, &order)?;
    let plans = plan_properties(tree, &class_groups)?;
    let (shared_strings, shared_index) = collect_shared_strings(&plans)?;

    let class_count = u32::try_from(class_groups.len())
        .map_err(|_| BinaryError::InvalidTree("too many classes to encode"))?;
    let instance_count = u32::try_from(order.len())
        .map_err(|_| BinaryError::InvalidTree("too many instances to encode"))?;

    write_file_header(writer, class_count, instance_count)?;

    if !tree.metadata.is_empty() {
        let mut payload = Vec::new();
        let count = u32::try_from(tree.metadata.len())
            .map_err(|_| BinaryError::InvalidTree("too many metadata entries"))?;
        payload.extend_from_slice(&count.to_le_bytes());
        for (key, value) in &tree.metadata {
            write_string(&mut payload, key)?;
            write_string(&mut payload, value)?;
        }
        write_chunk(writer, *b"META", &payload, true)?;
    }

    if !shared_strings.is_empty() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&0u32.to_le_bytes());
        let count = u32::try_from(shared_strings.len())
            .map_err(|_| BinaryError::InvalidTree("too many shared strings"))?;
        payload.extend_from_slice(&count.to_le_bytes());
        for string in &shared_strings {
            payload.extend_from_slice(&[0u8; 16]);
            write_bytes(&mut payload, string.as_bytes())?;
        }
        write_chunk(writer, *b"SSTR", &payload, true)?;
    }

    for (class_id, group) in class_groups.iter().enumerate() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(class_id as u32).to_le_bytes());
        write_string(&mut payload, group.name)?;
        payload.push(0); // object format: regular instance
        let count = u32::try_from(group.referents.len())
            .map_err(|_| BinaryError::InvalidTree("too many instances in a class"))?;
        payload.extend_from_slice(&count.to_le_bytes());
        let referents: Vec<i32> = group
            .referents
            .iter()
            .map(|referent| binary_referent(Some(*referent)))
            .collect::<Result<_, _>>()?;
        let mut stream = Vec::new();
        super::transform::write_referents(&mut stream, &referents);
        payload.extend_from_slice(&stream);
        write_chunk(writer, *b"INST", &payload, true)?;
    }

    for plan in &plans {
        let mut payload = Vec::new();
        payload.extend_from_slice(&plan.class_id.to_le_bytes());
        write_string(&mut payload, plan.name)?;
        payload.push(plan.type_id);
        encode_values(plan.type_id, &plan.values, &shared_index, &mut payload)?;
        write_chunk(writer, *b"PROP", &payload, true)?;
    }

    let mut payload = Vec::new();
    payload.push(0);
    let count = u32::try_from(order.len())
        .map_err(|_| BinaryError::InvalidTree("too many instances to encode"))?;
    payload.extend_from_slice(&count.to_le_bytes());
    let children: Vec<i32> = order
        .iter()
        .map(|referent| binary_referent(Some(*referent)))
        .collect::<Result<_, _>>()?;
    let mut parents: Vec<i32> = Vec::with_capacity(order.len());
    for referent in &order {
        let item = tree.items.get(referent).ok_or(BinaryError::InvalidTree(
            "a traversal referent is not in the tree",
        ))?;
        parents.push(binary_referent(item.parent)?);
    }
    let mut child_stream = Vec::new();
    super::transform::write_referents(&mut child_stream, &children);
    payload.extend_from_slice(&child_stream);
    let mut parent_stream = Vec::new();
    super::transform::write_referents(&mut parent_stream, &parents);
    payload.extend_from_slice(&parent_stream);
    write_chunk(writer, *b"PRNT", &payload, true)?;

    write_chunk(writer, END_NAME, &END_PAYLOAD, false)?;
    Ok(())
}

fn write_string(out: &mut Vec<u8>, text: &str) -> Result<(), BinaryError> {
    write_bytes(out, text.as_bytes())
}

fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), BinaryError> {
    let length = u32::try_from(bytes.len())
        .map_err(|_| BinaryError::InvalidTree("string is too long to encode"))?;
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

/// Rejects property references to instances the tree does not contain.
fn validate_property_references(tree: &Tree) -> Result<(), BinaryError> {
    for item in tree.items.values() {
        for value in item.properties.values() {
            let referent = match value {
                Variant::Ref(Some(referent)) => Some(*referent),
                Variant::Content(Content::Object(referent)) => Some(*referent),
                _ => None,
            };
            if let Some(referent) = referent
                && !tree.items.contains_key(&referent)
            {
                return Err(BinaryError::InvalidTree(
                    "a property references an item that is not in the tree",
                ));
            }
        }
    }
    Ok(())
}

/// One class's instances, in the order used by its `INST` and `PROP` chunks.
struct ClassGroup<'a> {
    name: &'a str,
    referents: Vec<Ref>,
}

/// One property of one class and the values for each instance.
struct PropertyPlan<'a> {
    class_id: u32,
    name: &'a str,
    type_id: u8,
    values: Vec<Option<&'a Variant>>,
}

/// A depth-first post-order traversal with consistency checks.
fn post_order(tree: &Tree) -> Result<Vec<Ref>, BinaryError> {
    enum Step {
        Enter(Ref),
        Exit(Ref),
    }

    let mut stack: Vec<Step> = tree
        .roots
        .iter()
        .rev()
        .map(|referent| Step::Enter(*referent))
        .collect();
    let mut seen = HashSet::new();
    let mut order = Vec::with_capacity(tree.items.len());
    while let Some(step) = stack.pop() {
        match step {
            Step::Enter(referent) => {
                if !seen.insert(referent) {
                    return Err(BinaryError::InvalidTree(
                        "an item is reachable more than once or forms a cycle",
                    ));
                }
                let item = tree.items.get(&referent).ok_or(BinaryError::InvalidTree(
                    "a root or child refers to an item that is not in the tree",
                ))?;
                if item.referent != referent {
                    return Err(BinaryError::InvalidTree(
                        "an item's referent does not match its map key",
                    ));
                }
                stack.push(Step::Exit(referent));
                for &child in item.children.iter().rev() {
                    let child_item = tree.items.get(&child).ok_or(BinaryError::InvalidTree(
                        "a child refers to an item that is not in the tree",
                    ))?;
                    if child_item.parent != Some(referent) {
                        return Err(BinaryError::InvalidTree(
                            "a child does not point back at its parent",
                        ));
                    }
                    stack.push(Step::Enter(child));
                }
            }
            Step::Exit(referent) => order.push(referent),
        }
    }
    if seen.len() != tree.items.len() {
        return Err(BinaryError::InvalidTree(
            "an item is not reachable from the roots",
        ));
    }
    for &root in &tree.roots {
        let item = tree.items.get(&root).ok_or(BinaryError::InvalidTree(
            "a root refers to an item that is not in the tree",
        ))?;
        if item.parent.is_some() {
            return Err(BinaryError::InvalidTree("a root item has a parent"));
        }
    }
    Ok(order)
}

fn group_by_class<'a>(tree: &'a Tree, order: &[Ref]) -> Result<Vec<ClassGroup<'a>>, BinaryError> {
    let mut lookup: HashMap<&'a str, usize> = HashMap::new();
    let mut groups: Vec<ClassGroup<'a>> = Vec::new();
    for &referent in order {
        let item = tree.items.get(&referent).ok_or(BinaryError::InvalidTree(
            "a traversal referent is not in the tree",
        ))?;
        let index = match lookup.get(item.class.as_str()) {
            Some(&index) => index,
            None => {
                let index = groups.len();
                lookup.insert(item.class.as_str(), index);
                groups.push(ClassGroup {
                    name: item.class.as_str(),
                    referents: Vec::new(),
                });
                index
            }
        };
        groups[index].referents.push(referent);
    }
    Ok(groups)
}

fn plan_properties<'a>(
    tree: &'a Tree,
    class_groups: &[ClassGroup<'a>],
) -> Result<Vec<PropertyPlan<'a>>, BinaryError> {
    let mut plans = Vec::new();
    for (class_id, group) in class_groups.iter().enumerate() {
        let mut names: BTreeSet<&'a str> = BTreeSet::new();
        for &referent in &group.referents {
            let item = tree.items.get(&referent).ok_or(BinaryError::InvalidTree(
                "a class referent is not in the tree",
            ))?;
            for name in item.properties.keys() {
                names.insert(name.as_str());
            }
        }
        names.insert("Name");
        for name in names {
            let mut observed: Vec<u8> = Vec::new();
            let mut values = Vec::with_capacity(group.referents.len());
            for &referent in &group.referents {
                let item = tree.items.get(&referent).ok_or(BinaryError::InvalidTree(
                    "a class referent is not in the tree",
                ))?;
                let value = item.properties.get(name);
                if let Some(value) = value {
                    let value_type = binary_type_id(value)?;
                    if !observed.contains(&value_type) {
                        observed.push(value_type);
                    }
                }
                values.push(value);
            }
            // `String` and `Bytecode` share one byte layout, so a property
            // whose instances mix plain strings and binary strings can still
            // be written in one chunk. Prefer String when any value is text.
            let type_id = if observed
                .iter()
                .all(|value_type| *value_type == types::STRING || *value_type == types::BYTECODE)
            {
                if observed.is_empty() || observed.contains(&types::STRING) {
                    types::STRING
                } else {
                    types::BYTECODE
                }
            } else if observed.len() == 1 {
                observed[0]
            } else {
                return Err(BinaryError::InvalidTree(
                    "a property has different types across one class",
                ));
            };
            if name == "Name" && type_id != types::STRING {
                return Err(BinaryError::InvalidTree("Name must be a string"));
            }
            plans.push(PropertyPlan {
                class_id: class_id as u32,
                name,
                type_id,
                values,
            });
        }
    }
    Ok(plans)
}

/// Collects every shared string in first-use order.
fn collect_shared_strings(
    plans: &[PropertyPlan<'_>],
) -> Result<(Vec<SharedString>, HashMap<SharedString, u32>), BinaryError> {
    let empty = SharedString::new(Vec::new());
    let mut strings = Vec::new();
    let mut index = HashMap::new();
    for plan in plans {
        if plan.type_id != types::SHARED_STRING {
            continue;
        }
        for slot in &plan.values {
            let string = match slot {
                None => &empty,
                Some(Variant::SharedString(string)) => string,
                Some(Variant::NetAssetRef(string)) => &string.0,
                Some(_) => {
                    return Err(BinaryError::InvalidProperty(
                        "expected a SharedString or NetAssetRef value",
                    ));
                }
            };
            if !index.contains_key(string) {
                let position = u32::try_from(strings.len())
                    .map_err(|_| BinaryError::InvalidTree("too many distinct shared strings"))?;
                index.insert(string.clone(), position);
                strings.push(string.clone());
            }
        }
    }
    Ok((strings, index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Item;
    use crate::binary::reader::read;
    use std::collections::BTreeMap;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("test hex byte"))
            .collect()
    }

    fn item(referent: Ref, class: &str, parent: Option<Ref>, children: Vec<Ref>) -> Item {
        Item {
            referent,
            class: class.to_owned(),
            properties: BTreeMap::new(),
            children,
            parent,
        }
    }

    #[test]
    fn vector_7_1_10_writer_produces_the_file_exactly() {
        let expected = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 \
             49 4E 53 54 00 00 00 00 17 00 00 00 00 00 00 00 \
             00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 \
             01 00 00 00 00 00 00 00 \
             50 52 4F 50 00 00 00 00 12 00 00 00 00 00 00 00 \
             00 00 00 00 04 00 00 00 4E 61 6D 65 01 \
             01 00 00 00 41 \
             50 52 4E 54 00 00 00 00 0D 00 00 00 00 00 00 00 \
             00 01 00 00 00 00 00 00 00 00 00 00 01 \
             45 4E 44 00 00 00 00 00 09 00 00 00 00 00 00 00 \
             3C 2F 72 6F 62 6C 6F 78 3E");
        let referent = Ref::new(1).expect("ref");
        let mut folder = item(referent, "Folder", None, Vec::new());
        folder
            .properties
            .insert(String::from("Name"), Variant::String(String::from("A")));
        let tree = Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, folder)]),
            metadata: BTreeMap::new(),
        };
        let mut written = Vec::new();
        write(&tree, &mut written).expect("write");
        assert_eq!(written, expected);
        assert_eq!(read(&written).expect("read"), tree);
    }

    #[test]
    fn preserves_non_sequential_referents_and_parent_order() {
        let parent = Ref::new(10).expect("ref");
        let child = Ref::new(3).expect("ref");
        let mut parent_item = item(parent, "Folder", None, vec![child]);
        parent_item.properties.insert(
            String::from("Name"),
            Variant::String(String::from("parent")),
        );
        let mut child_item = item(child, "Part", Some(parent), Vec::new());
        child_item
            .properties
            .insert(String::from("Name"), Variant::String(String::from("child")));
        let tree = Tree {
            roots: vec![parent],
            items: HashMap::from([(parent, parent_item), (child, child_item)]),
            metadata: BTreeMap::from([(String::from("ExplicitAutoJoints"), String::from("true"))]),
        };
        let mut written = Vec::new();
        write(&tree, &mut written).expect("write");
        let decoded = read(&written).expect("read");
        assert_eq!(decoded, tree);
    }

    #[test]
    fn values_without_an_encoding_are_reported() {
        let referent = Ref::new(1).expect("ref");
        let mut folder = item(referent, "Folder", None, Vec::new());
        folder
            .properties
            .insert(String::from("Name"), Variant::String(String::from("A")));
        folder.properties.insert(
            String::from("Region"),
            Variant::Region3(rbx_variant::Region3::default()),
        );
        let tree = Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, folder)]),
            metadata: BTreeMap::new(),
        };
        let mut written = Vec::new();
        assert!(matches!(
            write(&tree, &mut written),
            Err(BinaryError::UnsupportedValue(
                rbx_variant::VariantType::Region3
            ))
        ));
    }

    #[test]
    fn inconsistent_trees_are_rejected() {
        let referent = Ref::new(1).expect("ref");
        let missing = Ref::new(2).expect("ref");
        let tree = Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, item(referent, "Folder", None, vec![missing]))]),
            metadata: BTreeMap::new(),
        };
        let mut written = Vec::new();
        assert!(matches!(
            write(&tree, &mut written),
            Err(BinaryError::InvalidTree(_))
        ));

        let tree = Tree {
            roots: vec![missing],
            items: HashMap::new(),
            metadata: BTreeMap::new(),
        };
        assert!(matches!(
            write(&tree, &mut written),
            Err(BinaryError::InvalidTree(_))
        ));
    }

    #[test]
    fn name_must_be_a_string() {
        let referent = Ref::new(1).expect("ref");
        let mut folder = item(referent, "Folder", None, Vec::new());
        folder
            .properties
            .insert(String::from("Name"), Variant::Int32(3));
        let tree = Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, folder)]),
            metadata: BTreeMap::new(),
        };
        let mut written = Vec::new();
        assert!(matches!(
            write(&tree, &mut written),
            Err(BinaryError::InvalidTree("Name must be a string"))
        ));
    }

    #[test]
    fn property_references_must_name_tree_items() {
        let referent = Ref::new(1).expect("ref");
        let missing = Ref::new(9).expect("ref");
        let mut folder = item(referent, "Folder", None, Vec::new());
        folder
            .properties
            .insert(String::from("Name"), Variant::String(String::from("A")));
        folder
            .properties
            .insert(String::from("Target"), Variant::Ref(Some(missing)));
        let tree = Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, folder)]),
            metadata: BTreeMap::new(),
        };
        let mut written = Vec::new();
        assert!(matches!(
            write(&tree, &mut written),
            Err(BinaryError::InvalidTree(
                "a property references an item that is not in the tree"
            ))
        ));
    }
}
