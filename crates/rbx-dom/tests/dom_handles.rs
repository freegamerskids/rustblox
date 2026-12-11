//! A cloned `Dom` is another handle to the same tree.

use std::cell::RefCell;
use std::rc::Rc;

use rbx_dom::Dom;

#[test]
fn cloned_handles_share_one_tree() {
    let first = Dom::with_reflection();
    let second = first.clone();
    assert_eq!(first.identity(), second.identity());

    let folder = first.new_instance("Folder").expect("folder");
    folder.set_name("Shared").expect("set name");
    folder.set_parent(Some(&first.root())).expect("parent");
    let found = second
        .root()
        .find_first_child("Shared", false)
        .expect("created through the first handle");
    assert!(found.is_same_tree(&second.root()));
    assert_eq!(found.referent(), folder.referent());

    let other = second.new_instance("Folder").expect("folder");
    other
        .set_parent(Some(&first.root()))
        .expect("parent through the other handle");
    assert_eq!(first.root().children().len(), 2);
}

#[test]
fn cloned_handles_share_the_event_hub() {
    let first = Dom::with_reflection();
    let second = first.clone();
    let seen = Rc::new(RefCell::new(0usize));
    let counter = Rc::clone(&seen);
    first.set_event_observer(Some(Rc::new(move |_| {
        *counter.borrow_mut() += 1;
    })));

    let child = second.new_instance("Folder").expect("folder");
    child
        .set_parent(Some(&second.root()))
        .expect("parent through the second handle");
    assert!(
        *seen.borrow() > 0,
        "observer registered on the first handle saw the second handle"
    );
}

#[test]
fn change_tags_track_every_observable_mutation() {
    let dom = Dom::with_reflection();
    let root = dom.root();

    let epoch = dom.change_epoch();
    let structure = dom.structure_epoch();
    let folder = dom.new_instance("Folder").expect("folder");
    folder.set_parent(Some(&root)).expect("parent");
    assert!(dom.change_epoch() > epoch, "parenting records a change");
    assert!(
        dom.structure_epoch() > structure,
        "parenting records a structural change"
    );
    assert_eq!(dom.class_change_epoch("Folder"), dom.change_epoch());
    assert_eq!(
        folder.last_change_epoch(),
        dom.change_epoch(),
        "the moved instance is tagged too"
    );

    let last = folder.last_change_epoch();
    folder
        .set_property("Archivable", rbx_variant::Variant::Bool(false))
        .expect("archivable");
    assert!(folder.last_change_epoch() > last);
    assert!(dom.change_epoch() > last);

    let tags = dom.tags_epoch();
    folder.add_tag("Selected").expect("tag");
    assert!(dom.tags_epoch() > tags, "tag changes have their own tag");

    let archived = folder.last_change_epoch();
    folder
        .set_property("Archivable", rbx_variant::Variant::Bool(false))
        .expect("same value");
    assert_eq!(
        folder.last_change_epoch(),
        archived,
        "an equal-value write records no occurrence"
    );

    let structure = dom.structure_epoch();
    folder.destroy().expect("destroy");
    assert!(
        dom.structure_epoch() > structure,
        "destroying a subtree records a structural change"
    );
}

#[test]
fn interface_tags_follow_inheritance() {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let part = dom.new_instance("Part").expect("part");
    part.set_parent(Some(&root)).expect("parent");
    let mesh = dom.new_instance("MeshPart").expect("mesh part");
    mesh.set_parent(Some(&root)).expect("parent");

    let base_parts = dom.interface_change_epoch("BasePart");
    assert!(base_parts > 0, "creating BasePart subclasses tags BasePart");
    let gui = dom.interface_change_epoch("GuiObject");
    part.set_property("Anchored", rbx_variant::Variant::Bool(true))
        .expect("anchored");
    assert!(dom.interface_change_epoch("BasePart") > base_parts);
    assert_eq!(
        dom.interface_change_epoch("GuiObject"),
        gui,
        "a BasePart change is not a GUI change"
    );

    let frame = dom.new_instance("Frame").expect("frame");
    frame.set_parent(Some(&root)).expect("parent");
    let gui = dom.interface_change_epoch("GuiObject");
    frame
        .set_property("Visible", rbx_variant::Variant::Bool(false))
        .expect("visible");
    assert!(dom.interface_change_epoch("GuiObject") > gui);
}
