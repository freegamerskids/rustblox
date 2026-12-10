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
