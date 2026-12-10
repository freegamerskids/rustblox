//! Every test vector from `docs/spec/dom-instance.md`, plus the fixture class
//! registry the vectors assume.
//!
//! The tree records occurrences for every signal; a host only observes the
//! signals it connected to. The tests below filter the stream to the signals
//! each vector lists as connected, exactly as a script's connections would.

use std::cell::RefCell;
use std::rc::Rc;

use rbx_dom::{
    ClassRegistry, Dom, DomError, Event, EventArgs, Instance, Signal, SignalKind, Timing,
};
use rbx_variant::{
    BrickColor, CFrame, Color3, ColorSequence, EnumValue, Font, FontStyle, NumberRange,
    NumberSequence, Rect, UDim, UDim2, Variant, Vector2, Vector3,
};

/// The small class hierarchy the vectors assume.
struct TestClasses;

fn parents(class: &str) -> &'static [&'static str] {
    match class {
        "DataModel" | "Workspace" | "RunService" | "CollectionService" | "Model" | "Folder"
        | "ObjectValue" | "Script" => &["Instance", "Object"],
        "Part" => &["BasePart", "Instance", "Object"],
        "BasePart" => &["Instance", "Object"],
        "Instance" => &["Object"],
        _ => &[],
    }
}

impl ClassRegistry for TestClasses {
    fn is_known(&self, class: &str) -> bool {
        matches!(
            class,
            "DataModel"
                | "Instance"
                | "Object"
                | "BasePart"
                | "Workspace"
                | "RunService"
                | "CollectionService"
                | "Model"
                | "Part"
                | "Folder"
                | "ObjectValue"
                | "Script"
        )
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        class == base || parents(class).contains(&base)
    }

    fn is_creatable(&self, class: &str) -> bool {
        !matches!(
            class,
            "DataModel"
                | "Instance"
                | "Object"
                | "BasePart"
                | "Workspace"
                | "RunService"
                | "CollectionService"
        )
    }

    fn is_service(&self, class: &str) -> bool {
        matches!(class, "Workspace" | "RunService" | "CollectionService")
    }

    fn default_name(&self, class: &str) -> String {
        match class {
            "DataModel" => "Game".to_owned(),
            "RunService" => "Run Service".to_owned(),
            _ => class.to_owned(),
        }
    }
}

fn dom() -> Dom {
    Dom::new(TestClasses)
}

fn instance(dom: &Dom, class: &str) -> Instance {
    dom.new_instance(class)
        .unwrap_or_else(|error| panic!("creating {class}: {error}"))
}

fn named(dom: &Dom, class: &str, name: &str) -> Instance {
    let instance = instance(dom, class);
    instance.set_name(name).unwrap();
    instance
}

fn filter(events: &[Event], signals: &[Signal]) -> Vec<(Signal, EventArgs)> {
    events
        .iter()
        .filter(|event| signals.contains(event.signal()))
        .map(|event| (event.signal().clone(), event.args().clone()))
        .collect()
}

fn observed(dom: &Dom, signals: &[Signal]) -> Vec<(Signal, EventArgs)> {
    filter(&dom.drain_events(), signals)
}

fn assert_deferred_once(events: &[Event], signal: &Signal) {
    let occurrences: Vec<&Event> = events
        .iter()
        .filter(|event| event.signal() == signal)
        .collect();
    assert_eq!(occurrences.len(), 1, "expected one {signal:?}");
    assert_eq!(occurrences[0].timing(), Timing::Deferred);
}

fn sorted(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values
}

#[test]
fn v1_reparent_subtree() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    let r = named(&dom, "Folder", "R");
    a.set_parent(Some(&w)).unwrap();
    b.set_parent(Some(&a)).unwrap();
    r.set_parent(Some(&w)).unwrap();
    dom.drain_events();

    let signals = [
        w.descendant_removing_signal(),
        w.child_removed_signal(),
        r.child_added_signal(),
        r.descendant_added_signal(),
        a.ancestry_changed_signal(),
        b.ancestry_changed_signal(),
        a.changed_signal(),
        a.get_property_changed_signal("Parent"),
    ];

    a.set_parent(Some(&r)).unwrap();
    assert_eq!(
        observed(&dom, &signals),
        vec![
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(a.referent())
            ),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(b.referent())
            ),
            (w.child_removed_signal(), EventArgs::Instance(a.referent())),
            (r.child_added_signal(), EventArgs::Instance(a.referent())),
            (
                r.descendant_added_signal(),
                EventArgs::Instance(a.referent())
            ),
            (
                r.descendant_added_signal(),
                EventArgs::Instance(b.referent())
            ),
            (
                a.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: Some(r.referent()),
                }
            ),
            (
                b.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: Some(r.referent()),
                }
            ),
            (a.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (a.get_property_changed_signal("Parent"), EventArgs::None),
        ]
    );

    assert_eq!(a.parent(), Some(r.clone()));
    assert_eq!(b.parent(), Some(a.clone()));
    assert_eq!(b.find_first_ancestor("W"), Some(w.clone()));
    assert_eq!(w.children(), vec![r.clone()]);
    assert_eq!(r.children(), vec![a.clone()]);

    assert!(observed(&dom, &[b.get_property_changed_signal("Parent")]).is_empty());
    assert!(observed(&dom, &[a.child_added_signal()]).is_empty());

    a.set_parent(Some(&r)).unwrap();
    assert!(dom.drain_events().is_empty());

    a.set_parent(Some(&w)).unwrap();
    assert_eq!(w.children(), vec![r, a]);
}

#[test]
fn v2_detach_to_nil() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    a.set_parent(Some(&w)).unwrap();
    b.set_parent(Some(&a)).unwrap();
    dom.drain_events();

    let signals = [
        w.descendant_removing_signal(),
        w.child_removed_signal(),
        a.ancestry_changed_signal(),
        b.ancestry_changed_signal(),
        a.changed_signal(),
        a.get_property_changed_signal("Parent"),
    ];

    a.set_parent(None).unwrap();
    assert_eq!(
        observed(&dom, &signals),
        vec![
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(a.referent())
            ),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(b.referent())
            ),
            (w.child_removed_signal(), EventArgs::Instance(a.referent())),
            (
                a.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (
                b.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (a.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (a.get_property_changed_signal("Parent"), EventArgs::None),
        ]
    );

    assert!(w.children().is_empty());
    assert_eq!(a.parent(), None);
    assert_eq!(b.parent(), Some(a.clone()));

    let addition_signals = [
        w.child_added_signal(),
        w.descendant_added_signal(),
        a.child_added_signal(),
    ];
    assert!(observed(&dom, &addition_signals).is_empty());
}

#[test]
fn v3_noop_parent_assignment() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    a.set_parent(Some(&w)).unwrap();
    dom.drain_events();

    a.set_parent(Some(&w)).unwrap();
    assert!(dom.drain_events().is_empty());
    assert_eq!(w.children(), vec![a]);
}

#[test]
fn v4_cycle_rejection() {
    let dom = dom();
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    b.set_parent(Some(&a)).unwrap();
    dom.drain_events();

    assert_eq!(a.set_parent(Some(&a)), Err(DomError::CircularReference));
    assert!(dom.drain_events().is_empty());
    assert_eq!(a.parent(), None);

    assert_eq!(a.set_parent(Some(&b)), Err(DomError::CircularReference));
    assert!(dom.drain_events().is_empty());
    assert_eq!(a.parent(), None);
    assert_eq!(b.parent(), Some(a.clone()));

    b.set_parent(Some(&a)).unwrap();
    assert!(dom.drain_events().is_empty());
    assert_eq!(b.parent(), Some(a));
}

#[test]
fn v5_destroy_leaf() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    a.set_parent(Some(&w)).unwrap();
    dom.drain_events();

    let signals = [
        a.destroying_signal(),
        w.descendant_removing_signal(),
        w.child_removed_signal(),
        a.ancestry_changed_signal(),
        a.changed_signal(),
        a.get_property_changed_signal("Parent"),
    ];

    a.destroy().unwrap();
    assert_eq!(
        observed(&dom, &signals),
        vec![
            (a.destroying_signal(), EventArgs::None),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(a.referent())
            ),
            (w.child_removed_signal(), EventArgs::Instance(a.referent())),
            (
                a.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (a.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (a.get_property_changed_signal("Parent"), EventArgs::None),
        ]
    );

    assert!(w.children().is_empty());
    assert_eq!(a.parent(), None);
    assert_eq!(a.set_parent(Some(&w)), Err(DomError::ParentLocked));
    assert_eq!(a.set_parent(None), Err(DomError::ParentLocked));
    assert_eq!(a.name(), "A");
    assert!(a.attributes().is_empty());
    assert!(a.children().is_empty());

    a.destroy().unwrap();
    assert!(dom.drain_events().is_empty());

    let b = named(&dom, "Folder", "B");
    let child_added = a.child_added_signal();
    b.set_parent(Some(&a)).unwrap();
    assert_eq!(
        observed(&dom, std::slice::from_ref(&child_added)),
        vec![(a.child_added_signal(), EventArgs::Instance(b.referent()))]
    );
    assert_eq!(b.find_first_ancestor("W"), None);

    let a_clone = a.clone_instance().unwrap().expect("A is archivable");
    a_clone.set_parent(Some(&w)).unwrap();
    assert_eq!(a_clone.parent(), Some(w));
}

#[test]
fn v6_destroy_subtree() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    let c = named(&dom, "Folder", "C");
    let d = named(&dom, "Folder", "D");
    a.set_parent(Some(&w)).unwrap();
    b.set_parent(Some(&a)).unwrap();
    c.set_parent(Some(&a)).unwrap();
    d.set_parent(Some(&b)).unwrap();
    dom.drain_events();

    let signals = [
        w.descendant_removing_signal(),
        w.child_removed_signal(),
        a.destroying_signal(),
        a.ancestry_changed_signal(),
        a.changed_signal(),
        a.get_property_changed_signal("Parent"),
        b.destroying_signal(),
        b.ancestry_changed_signal(),
        b.changed_signal(),
        b.get_property_changed_signal("Parent"),
        c.destroying_signal(),
        c.ancestry_changed_signal(),
        c.changed_signal(),
        c.get_property_changed_signal("Parent"),
        d.destroying_signal(),
        d.ancestry_changed_signal(),
        d.changed_signal(),
        d.get_property_changed_signal("Parent"),
    ];

    a.destroy().unwrap();
    assert_eq!(
        observed(&dom, &signals),
        vec![
            (a.destroying_signal(), EventArgs::None),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(a.referent())
            ),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(b.referent())
            ),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(c.referent())
            ),
            (
                w.descendant_removing_signal(),
                EventArgs::Instance(d.referent())
            ),
            (w.child_removed_signal(), EventArgs::Instance(a.referent())),
            (
                a.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (
                b.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (
                c.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (
                d.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (a.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (a.get_property_changed_signal("Parent"), EventArgs::None),
            (b.destroying_signal(), EventArgs::None),
            (
                b.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: b.referent(),
                    parent: None,
                }
            ),
            (
                d.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: b.referent(),
                    parent: None,
                }
            ),
            (b.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (b.get_property_changed_signal("Parent"), EventArgs::None),
            (d.destroying_signal(), EventArgs::None),
            (
                d.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: d.referent(),
                    parent: None,
                }
            ),
            (d.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (d.get_property_changed_signal("Parent"), EventArgs::None),
            (c.destroying_signal(), EventArgs::None),
            (
                c.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: c.referent(),
                    parent: None,
                }
            ),
            (c.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (c.get_property_changed_signal("Parent"), EventArgs::None),
        ]
    );

    assert!(w.children().is_empty());
    for node in [&a, &b, &c, &d] {
        assert_eq!(node.parent(), None);
    }
    assert!(a.children().is_empty());
    assert!(b.children().is_empty());
    for (node, parent) in [
        (&a, Some(&w)),
        (&b, Some(&a)),
        (&c, Some(&a)),
        (&d, Some(&b)),
    ] {
        assert_eq!(node.set_parent(parent), Err(DomError::ParentLocked));
    }
    for node in [&a, &b, &c, &d] {
        assert!(!node.name().is_empty());
    }
}

#[test]
fn v7_clear_all_children() {
    let dom = dom();
    let f = named(&dom, "Folder", "F");
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    let c = named(&dom, "Folder", "C");
    a.set_parent(Some(&f)).unwrap();
    b.set_parent(Some(&a)).unwrap();
    c.set_parent(Some(&f)).unwrap();
    dom.drain_events();

    let signals = [
        f.descendant_removing_signal(),
        f.child_removed_signal(),
        a.destroying_signal(),
        b.destroying_signal(),
        c.destroying_signal(),
        a.ancestry_changed_signal(),
        a.changed_signal(),
        a.get_property_changed_signal("Parent"),
        b.ancestry_changed_signal(),
        b.changed_signal(),
        b.get_property_changed_signal("Parent"),
        c.ancestry_changed_signal(),
        c.changed_signal(),
        c.get_property_changed_signal("Parent"),
    ];

    f.clear_all_children().unwrap();
    assert_eq!(
        observed(&dom, &signals),
        vec![
            (a.destroying_signal(), EventArgs::None),
            (
                f.descendant_removing_signal(),
                EventArgs::Instance(a.referent())
            ),
            (
                f.descendant_removing_signal(),
                EventArgs::Instance(b.referent())
            ),
            (f.child_removed_signal(), EventArgs::Instance(a.referent())),
            (
                a.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (
                b.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: a.referent(),
                    parent: None,
                }
            ),
            (a.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (a.get_property_changed_signal("Parent"), EventArgs::None),
            (b.destroying_signal(), EventArgs::None),
            (
                b.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: b.referent(),
                    parent: None,
                }
            ),
            (b.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (b.get_property_changed_signal("Parent"), EventArgs::None),
            (c.destroying_signal(), EventArgs::None),
            (
                f.descendant_removing_signal(),
                EventArgs::Instance(c.referent())
            ),
            (f.child_removed_signal(), EventArgs::Instance(c.referent())),
            (
                c.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: c.referent(),
                    parent: None,
                }
            ),
            (c.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (c.get_property_changed_signal("Parent"), EventArgs::None),
        ]
    );

    assert!(f.children().is_empty());
    assert_eq!(f.parent(), None);
    for node in [&a, &b, &c] {
        assert_eq!(node.parent(), None);
        assert_eq!(node.set_parent(None), Err(DomError::ParentLocked));
    }
    assert!(a.children().is_empty());

    let w = named(&dom, "Folder", "W");
    f.set_parent(Some(&w)).unwrap();
    assert_eq!(f.parent(), Some(w));
}

#[test]
fn v8_clone_and_archivable() {
    let dom = dom();
    let m = named(&dom, "Model", "M");
    let p = named(&dom, "Part", "P");
    let v = named(&dom, "ObjectValue", "V");
    let o = named(&dom, "ObjectValue", "O");
    let w = named(&dom, "Folder", "W");
    let q = named(&dom, "Part", "Q");
    let q2 = named(&dom, "Folder", "Q2");
    let s = named(&dom, "Script", "S");

    v.set_property("Value", Variant::Ref(Some(p.referent())))
        .unwrap();
    o.set_property("Value", Variant::Ref(Some(w.referent())))
        .unwrap();
    p.set_parent(Some(&m)).unwrap();
    v.set_parent(Some(&p)).unwrap();
    o.set_parent(Some(&m)).unwrap();
    q.set_parent(Some(&m)).unwrap();
    q2.set_parent(Some(&q)).unwrap();
    s.set_parent(Some(&m)).unwrap();
    q.set_archivable(false).unwrap();
    m.set_attribute("Kind", Variant::String("model".to_owned()))
        .unwrap();
    p.add_tag("Tagged").unwrap();
    dom.drain_events();

    let m2 = m.clone_instance().unwrap().expect("M is archivable");

    assert_ne!(m2, m);
    assert_eq!(m2.class_name(), "Model");
    assert_eq!(m2.parent(), None);
    let m2_names: Vec<String> = m2.children().iter().map(Instance::name).collect();
    assert_eq!(m2_names, vec!["P", "O", "S"]);

    let p2 = m2.find_first_child("P", false).expect("P was copied");
    assert_ne!(p2, p);
    let v2 = p2
        .find_first_child_of_class("ObjectValue")
        .expect("V was copied");
    assert_eq!(
        v2.get_property("Value"),
        Some(Variant::Ref(Some(p2.referent())))
    );
    let o2 = m2.find_first_child("O", false).expect("O was copied");
    assert_eq!(
        o2.get_property("Value"),
        Some(Variant::Ref(Some(w.referent())))
    );
    assert_eq!(m2.find_first_child("Q", false), None);
    assert_eq!(m2.find_first_child("Q2", true), None);

    let m_names: Vec<String> = m.children().iter().map(Instance::name).collect();
    assert_eq!(m_names, vec!["P", "O", "Q", "S"]);
    assert_eq!(q.children(), vec![q2.clone()]);
    assert_eq!(
        v.get_property("Value"),
        Some(Variant::Ref(Some(p.referent())))
    );

    assert!(dom.drain_events().is_empty());
    assert_eq!(
        m2.get_attribute("Kind"),
        Some(Variant::String("model".to_owned()))
    );
    assert!(p2.has_tag("Tagged"));

    let fresh = instance(&dom, "Folder");
    assert!(fresh.archivable());

    m.set_archivable(false).unwrap();
    assert!(m.clone_instance().unwrap().is_none());
    m.set_archivable(true).unwrap();

    assert!(q.clone_instance().unwrap().is_none());

    m.set_archivable(false).unwrap();
    let existing = m.copy_without_descendants().unwrap();
    assert_eq!(existing.class_name(), "Model");
    assert_eq!(existing.parent(), None);
    assert!(existing.children().is_empty());
}

#[test]
fn v9_child_order_and_traversal() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let b = named(&dom, "Folder", "B");
    let b1 = named(&dom, "Folder", "B1");
    let target_b1 = named(&dom, "Folder", "Target");
    let c = named(&dom, "Folder", "C");
    let target_c = named(&dom, "Folder", "Target");
    b.set_parent(Some(&w)).unwrap();
    b1.set_parent(Some(&b)).unwrap();
    target_b1.set_parent(Some(&b1)).unwrap();
    c.set_parent(Some(&w)).unwrap();
    target_c.set_parent(Some(&c)).unwrap();
    dom.drain_events();

    assert_eq!(w.children(), vec![b.clone(), c.clone()]);
    assert_eq!(
        w.descendants(),
        vec![
            b.clone(),
            b1.clone(),
            target_b1.clone(),
            c.clone(),
            target_c.clone()
        ]
    );
    assert_eq!(w.find_first_child("Target", false), None);
    assert_eq!(w.find_first_child("Target", true), Some(target_c.clone()));
    assert_eq!(w.find_first_child_of_class("Folder"), Some(b.clone()));
    assert_eq!(
        w.find_first_child_which_is_a("Folder", false),
        Some(b.clone())
    );
    assert_eq!(
        w.find_first_child_which_is_a("Folder", true),
        Some(b.clone())
    );
    assert_eq!(w.find_first_child("target", false), None);
    assert_eq!(target_b1.get_full_name(), "W.B.B1.Target");

    b1.set_name("Renamed").unwrap();
    assert_eq!(w.find_first_child("B1", true), None);
    assert_eq!(w.find_first_child("Renamed", true), Some(b1.clone()));
    assert_eq!(target_b1.get_full_name(), "W.B.Renamed.Target");

    let a1 = named(&dom, "Folder", "A");
    let a2 = named(&dom, "Folder", "A");
    a1.set_parent(Some(&w)).unwrap();
    a2.set_parent(Some(&w)).unwrap();
    assert_eq!(w.find_first_child("A", false), Some(a1.clone()));
    let children = w.children();
    assert!(children.contains(&a1));
    assert!(children.contains(&a2));

    let name_child = named(&dom, "Folder", "Name");
    name_child.set_parent(Some(&w)).unwrap();
    assert_eq!(
        w.get_property("Name"),
        Some(Variant::String("W".to_owned()))
    );
    assert_eq!(w.find_first_child("Name", false), Some(name_child));
}

#[test]
fn v10_ancestor_descendant_and_is_a_matrix() {
    let dom = dom();
    let game = dom.root();
    let workspace = game.get_service("Workspace").unwrap().unwrap();
    let model = named(&dom, "Model", "Model");
    model.set_parent(Some(&workspace)).unwrap();
    let part = named(&dom, "Part", "Part");
    part.set_parent(Some(&model)).unwrap();

    assert_eq!(part.class_name(), "Part");
    assert!(part.is_a("Part"));
    assert!(part.is_a("BasePart"));
    assert!(part.is_a("Instance"));
    assert!(part.is_a("Object"));
    assert!(!part.is_a("part"));
    assert!(!part.is_a("Folder"));
    assert!(!part.is_a("NotAClass"));

    assert!(part.is_descendant_of(&workspace));
    assert!(part.is_descendant_of(&model));
    assert!(part.is_descendant_of(&game));
    assert!(!part.is_descendant_of(&part));
    assert!(workspace.is_ancestor_of(&part));
    assert!(!part.is_ancestor_of(&workspace));

    assert_eq!(workspace.find_first_ancestor("Workspace"), None);
    assert_eq!(part.find_first_ancestor("Model"), Some(model.clone()));
    assert_eq!(
        part.find_first_ancestor_of_class("Model"),
        Some(model.clone())
    );
    assert_eq!(part.find_first_ancestor_of_class("Instance"), None);
    assert_eq!(
        part.find_first_ancestor_which_is_a("Instance"),
        Some(model.clone())
    );
    assert_eq!(part.find_first_ancestor_which_is_a("BasePart"), None);
    assert_eq!(
        part.find_first_ancestor_of_class("DataModel"),
        Some(game.clone())
    );
    assert_eq!(part.find_first_ancestor_of_class("NotAClass"), None);
    assert!(game.is_a("DataModel"));
    assert!(game.is_a("Instance"));
    assert_eq!(game.parent(), None);
    assert!(!game.is_descendant_of(&game));

    part.set_parent(None).unwrap();
    assert!(!part.is_descendant_of(&game));
    assert!(!workspace.is_ancestor_of(&part));

    part.set_parent(Some(&game)).unwrap();
    assert!(part.is_descendant_of(&game));
}

fn assert_no_changed(events: &[Event], changed: &Signal) {
    assert!(
        events.iter().all(|event| event.signal() != changed),
        "Changed fired for an attribute operation"
    );
}

#[test]
fn v11_attributes() {
    let dom = dom();
    let f = named(&dom, "Folder", "F");
    let changed = f.changed_signal();
    let general = f.attribute_changed_signal();
    let speed = f.get_attribute_changed_signal("Speed");
    dom.drain_events();

    assert_eq!(f.get_attribute("Speed"), None);
    assert!(f.attributes().is_empty());

    f.set_attribute("Speed", Variant::Float64(12.5)).unwrap();
    assert_eq!(f.get_attribute("Speed"), Some(Variant::Float64(12.5)));
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, &[general.clone(), speed.clone()]),
        vec![
            (
                general.clone(),
                EventArgs::AttributeChanged("Speed".to_owned())
            ),
            (speed.clone(), EventArgs::None),
        ]
    );
    assert_no_changed(&events, &changed);

    f.set_attribute("Speed", Variant::Float64(12.5)).unwrap();
    assert!(dom.drain_events().is_empty());

    f.set_attribute("Speed", Variant::Float64(13.0)).unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, &[general.clone(), speed.clone()]),
        vec![
            (
                general.clone(),
                EventArgs::AttributeChanged("Speed".to_owned())
            ),
            (speed.clone(), EventArgs::None),
        ]
    );
    assert_no_changed(&events, &changed);

    let values = vec![
        ("Text", Variant::String("hello".to_owned())),
        ("Flag", Variant::Bool(true)),
        ("UDim", Variant::UDim(UDim::new(1.0, 2.0))),
        ("UDim2", Variant::UDim2(UDim2::new(1.0, 2.0, 3.0, 4.0))),
        ("Brick", Variant::BrickColor(BrickColor::from_number(21))),
        ("Color", Variant::Color3(Color3::new(1.0, 0.0, 0.0))),
        ("V2", Variant::Vector2(Vector2::new(1.0, 2.0))),
        ("V3", Variant::Vector3(Vector3::new(1.0, 2.0, 3.0))),
        ("CF", Variant::CFrame(CFrame::new(1.0, 2.0, 3.0))),
        (
            "NS",
            Variant::NumberSequence(NumberSequence::linear(0.0, 1.0)),
        ),
        (
            "CS",
            Variant::ColorSequence(ColorSequence::constant(Color3::new(1.0, 0.0, 0.0)).unwrap()),
        ),
        (
            "NR",
            Variant::NumberRange(NumberRange::try_new(1.0, 5.0).unwrap()),
        ),
        (
            "Rect",
            Variant::Rect(Rect::new(Vector2::new(0.0, 0.0), Vector2::new(10.0, 10.0))),
        ),
        (
            "Font",
            Variant::Font(Font {
                family: "rbxasset://fonts/families/SourceSansPro.json".to_owned(),
                weight: 400,
                style: FontStyle::Normal,
                cached_face_id: None,
            }),
        ),
    ];
    for (name, value) in values {
        f.set_attribute(name, value.clone()).unwrap();
        assert_eq!(f.get_attribute(name), Some(value));
        let specific = f.get_attribute_changed_signal(name);
        let events = dom.drain_events();
        assert_eq!(
            filter(&events, &[general.clone(), specific.clone()]),
            vec![
                (
                    general.clone(),
                    EventArgs::AttributeChanged(name.to_owned())
                ),
                (specific, EventArgs::None),
            ]
        );
        assert_no_changed(&events, &changed);
    }

    let other = instance(&dom, "Folder");
    let unsupported = [
        Variant::Ref(Some(other.referent())),
        Variant::Ref(None),
        Variant::BinaryString(vec![1, 2, 3]),
        Variant::Enum(EnumValue(1)),
        Variant::Int32(1),
        Variant::Int64(1),
        Variant::Float32(1.0),
    ];
    for value in unsupported {
        let ty = value.ty();
        assert_eq!(
            f.set_attribute("Unsupported", value),
            Err(DomError::UnsupportedAttributeType(ty))
        );
        assert_eq!(f.get_attribute("Unsupported"), None);
        assert!(dom.drain_events().is_empty());
    }

    let long_valid = "n".repeat(100);
    for name in ["Valid.Name-1_2/3", "A", long_valid.as_str()] {
        f.set_attribute(name, Variant::Bool(true)).unwrap();
        assert_eq!(f.get_attribute(name), Some(Variant::Bool(true)));
        dom.drain_events();
    }

    let long_invalid = "n".repeat(101);
    let invalid_names = [
        "has space".to_owned(),
        "@name".to_owned(),
        "name!".to_owned(),
        long_invalid,
        "RBXSecret".to_owned(),
        String::new(),
    ];
    for name in invalid_names {
        assert_eq!(
            f.set_attribute(&name, Variant::Bool(true)),
            Err(DomError::InvalidAttributeName(name.clone()))
        );
        assert_eq!(f.get_attribute(&name), None);
        assert!(dom.drain_events().is_empty());
    }

    f.remove_attribute("Speed").unwrap();
    assert_eq!(f.get_attribute("Speed"), None);
    assert!(!f.attributes().contains_key("Speed"));
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, &[general.clone(), speed.clone()]),
        vec![
            (
                general.clone(),
                EventArgs::AttributeChanged("Speed".to_owned())
            ),
            (speed.clone(), EventArgs::None),
        ]
    );
    assert_no_changed(&events, &changed);

    f.remove_attribute("Speed").unwrap();
    assert!(dom.drain_events().is_empty());

    assert_eq!(f.get_attribute_changed_signal("Speed"), speed);

    let f2 = f.clone_instance().unwrap().expect("F is archivable");
    assert!(dom.drain_events().is_empty());
    assert_eq!(
        f2.get_attribute("Text"),
        Some(Variant::String("hello".to_owned()))
    );
    f2.set_attribute("Text", Variant::String("bye".to_owned()))
        .unwrap();
    assert_eq!(
        f.get_attribute("Text"),
        Some(Variant::String("hello".to_owned()))
    );

    f.destroy().unwrap();
    assert_eq!(
        f.get_attribute("Text"),
        Some(Variant::String("hello".to_owned()))
    );
}

#[test]
fn v12_tags_and_collection_service() {
    let dom = dom();
    let game = dom.root();
    let workspace = game.get_service("Workspace").unwrap().unwrap();
    dom.drain_events();

    let f = named(&dom, "Folder", "F");
    dom.drain_events();

    let enemy_added = dom.get_instance_added_signal("Enemy");
    let enemy_removed = dom.get_instance_removed_signal("Enemy");
    let boss_added = dom.get_instance_added_signal("Boss");
    let boss_removed = dom.get_instance_removed_signal("Boss");
    let enemy_tag_added = dom.tag_added_signal("Enemy");
    let enemy_tag_removed = dom.tag_removed_signal("Enemy");
    let boss_tag_added = dom.tag_added_signal("Boss");
    let boss_tag_removed = dom.tag_removed_signal("Boss");

    f.add_tag("Enemy").unwrap();
    assert!(f.has_tag("Enemy"));
    assert_eq!(f.tags(), vec!["Enemy".to_owned()]);
    assert!(!dom.get_tagged("Enemy").contains(&f));
    assert!(!dom.get_all_tags().contains(&"Enemy".to_owned()));
    assert!(dom.drain_events().is_empty());

    f.set_parent(Some(&workspace)).unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, std::slice::from_ref(&enemy_added)),
        vec![(enemy_added.clone(), EventArgs::Instance(f.referent()))]
    );
    assert_deferred_once(&events, &enemy_tag_added);
    assert!(dom.get_tagged("Enemy").contains(&f));
    assert!(dom.get_all_tags().contains(&"Enemy".to_owned()));

    f.add_tag("Enemy").unwrap();
    assert!(dom.drain_events().is_empty());

    f.add_tag("Boss").unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, std::slice::from_ref(&boss_added)),
        vec![(boss_added.clone(), EventArgs::Instance(f.referent()))]
    );
    assert_deferred_once(&events, &boss_tag_added);
    assert_eq!(
        sorted(f.tags()),
        vec!["Boss".to_owned(), "Enemy".to_owned()]
    );

    f.remove_tag("Boss").unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, std::slice::from_ref(&boss_removed)),
        vec![(boss_removed.clone(), EventArgs::Instance(f.referent()))]
    );
    assert_deferred_once(&events, &boss_tag_removed);
    assert_eq!(f.tags(), vec!["Enemy".to_owned()]);

    f.remove_tag("Boss").unwrap();
    assert!(dom.drain_events().is_empty());

    f.remove_tag("Enemy").unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, std::slice::from_ref(&enemy_removed)),
        vec![(enemy_removed.clone(), EventArgs::Instance(f.referent()))]
    );
    assert_deferred_once(&events, &enemy_tag_removed);
    assert!(!dom.get_tagged("Enemy").contains(&f));
    assert!(!dom.get_all_tags().contains(&"Enemy".to_owned()));

    f.add_tag("Enemy").unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, std::slice::from_ref(&enemy_added)),
        vec![(enemy_added.clone(), EventArgs::Instance(f.referent()))]
    );
    assert_deferred_once(&events, &enemy_tag_added);

    f.add_tag("Other").unwrap();
    assert!(f.has_tag("Other"));
    assert!(dom.get_tagged("Other").contains(&f));
    dom.drain_events();

    assert_eq!(dom.get_instance_added_signal("Enemy"), enemy_added);
    assert_eq!(dom.get_instance_removed_signal("Enemy"), enemy_removed);
    assert_eq!(dom.tag_added_signal("Enemy"), enemy_tag_added);
    assert_eq!(dom.tag_removed_signal("Enemy"), enemy_tag_removed);

    f.add_tag("enemy").unwrap();
    assert!(f.has_tag("Enemy"));
    assert!(f.has_tag("enemy"));
    assert_eq!(
        sorted(f.tags()),
        vec!["Enemy".to_owned(), "Other".to_owned(), "enemy".to_owned()]
    );
    dom.drain_events();

    let clone = f.clone_instance().unwrap().expect("F is archivable");
    assert_eq!(sorted(clone.tags()), sorted(f.tags()));
    assert!(!dom.get_tagged("Enemy").contains(&clone));
    assert!(dom.drain_events().is_empty());

    let tags_before_destroy = f.tags();
    f.destroy().unwrap();
    let events = dom.drain_events();
    for tag in &tags_before_destroy {
        let removed = dom.get_instance_removed_signal(tag);
        assert_eq!(
            filter(&events, std::slice::from_ref(&removed)),
            vec![(removed, EventArgs::Instance(f.referent()))]
        );
        assert_deferred_once(&events, &dom.tag_removed_signal(tag));
    }
    assert!(!dom.get_tagged("Enemy").contains(&f));
    assert!(dom.get_all_tags().is_empty());
    assert_eq!(sorted(f.tags()), sorted(tags_before_destroy));

    assert!(f.add_tag("A\0B").is_err());
    assert!(!f.has_tag("A\0B"));
    assert!(dom.drain_events().is_empty());
}

#[test]
fn v13_name_parent_changed_and_property_signals() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let f = named(&dom, "Folder", "F");
    let c = named(&dom, "Folder", "Name");
    c.set_parent(Some(&f)).unwrap();
    dom.drain_events();

    let changed = f.changed_signal();
    let name_signal = f.get_property_changed_signal("Name");
    let parent_signal = f.get_property_changed_signal("Parent");

    f.set_name("A").unwrap();
    assert_eq!(
        observed(&dom, &[changed.clone(), name_signal.clone()]),
        vec![
            (changed.clone(), EventArgs::Changed("Name".to_owned())),
            (name_signal.clone(), EventArgs::None),
        ]
    );
    assert_eq!(f.children(), vec![c.clone()]);

    f.set_name("A").unwrap();
    assert!(dom.drain_events().is_empty());

    let long_name = "a".repeat(101);
    f.set_name(&long_name).unwrap();
    assert_eq!(f.name(), "a".repeat(100));
    let events = dom.drain_events();
    assert_eq!(
        filter(&events, &[changed.clone(), name_signal.clone()]),
        vec![
            (changed.clone(), EventArgs::Changed("Name".to_owned())),
            (name_signal.clone(), EventArgs::None),
        ]
    );

    assert_eq!(
        f.set_property("ClassName", Variant::String("Model".to_owned())),
        Err(DomError::ReadOnlyProperty("ClassName".to_owned()))
    );
    assert_eq!(f.class_name(), "Folder");
    assert!(dom.drain_events().is_empty());

    assert_eq!(f.get_property("Name"), Some(Variant::String(f.name())));
    assert_eq!(f.find_first_child("Name", false), Some(c.clone()));

    c.set_name("B").unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(
            &events,
            &[c.changed_signal(), c.get_property_changed_signal("Name")]
        ),
        vec![
            (c.changed_signal(), EventArgs::Changed("Name".to_owned())),
            (c.get_property_changed_signal("Name"), EventArgs::None),
        ]
    );
    assert!(filter(&events, &[f.child_added_signal()]).is_empty());

    f.set_parent(Some(&w)).unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(
            &events,
            &[
                w.child_added_signal(),
                f.ancestry_changed_signal(),
                f.changed_signal(),
                parent_signal.clone(),
            ]
        ),
        vec![
            (w.child_added_signal(), EventArgs::Instance(f.referent())),
            (
                f.ancestry_changed_signal(),
                EventArgs::Ancestry {
                    child: f.referent(),
                    parent: Some(w.referent()),
                }
            ),
            (f.changed_signal(), EventArgs::Changed("Parent".to_owned())),
            (parent_signal.clone(), EventArgs::None),
        ]
    );
    assert_eq!(
        filter(&events, &[w.descendant_added_signal()]),
        vec![
            (
                w.descendant_added_signal(),
                EventArgs::Instance(f.referent())
            ),
            (
                w.descendant_added_signal(),
                EventArgs::Instance(c.referent())
            ),
        ]
    );
    assert_eq!(f.parent(), Some(w.clone()));

    f.set_parent(Some(&w)).unwrap();
    assert!(dom.drain_events().is_empty());
}

#[test]
fn v14_data_model_services_and_direct_children() {
    let dom = dom();
    let game = dom.root();
    assert_eq!(game.class_name(), "DataModel");
    assert_eq!(game.parent(), None);
    assert!(game.is_a("DataModel"));
    assert!(game.is_a("Instance"));

    let workspace = game.get_service("Workspace").unwrap().unwrap();
    assert_eq!(workspace.class_name(), "Workspace");
    assert_eq!(workspace.parent(), Some(game.clone()));
    assert_eq!(
        game.get_service("Workspace").unwrap(),
        Some(workspace.clone())
    );
    assert_eq!(
        game.find_service("Workspace").unwrap(),
        Some(workspace.clone())
    );

    assert_eq!(game.get_service("Folder").unwrap(), None);
    assert!(matches!(
        game.find_service("NotAClass"),
        Err(DomError::UnknownClass(_))
    ));

    let run_service = game.get_service("RunService").unwrap().unwrap();
    assert_eq!(run_service.class_name(), "RunService");
    assert_eq!(run_service.name(), "Run Service");

    assert!(dom.new_instance("Workspace").is_err());
    assert!(dom.new_instance("DataModel").is_err());
    let part = dom.new_instance("Part").unwrap();
    assert_eq!(part.parent(), None);

    let folder = named(&dom, "Folder", "F");
    folder.set_parent(Some(&game)).unwrap();
    assert!(game.children().contains(&folder));
    assert!(folder.is_descendant_of(&game));

    dom.drain_events();
    let collection_service = game.get_service("CollectionService").unwrap().unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(
            &events,
            &[
                game.child_added_signal(),
                game.descendant_added_signal(),
                game.service_added_signal(),
            ]
        ),
        vec![
            (
                game.child_added_signal(),
                EventArgs::Instance(collection_service.referent())
            ),
            (
                game.descendant_added_signal(),
                EventArgs::Instance(collection_service.referent())
            ),
            (
                game.service_added_signal(),
                EventArgs::Instance(collection_service.referent())
            ),
        ]
    );

    assert_eq!(
        workspace.set_parent(Some(&folder)),
        Err(DomError::ParentLocked)
    );
    assert_eq!(
        game.destroy(),
        Err(DomError::NotDestroyable("DataModel".to_owned()))
    );
}

#[test]
fn v15_instance_new_with_parent() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    dom.drain_events();

    let child_added = w.child_added_signal();
    let child = dom.new_instance_with_parent("Folder", Some(&w)).unwrap();
    assert_eq!(child.class_name(), "Folder");
    assert_eq!(child.parent(), Some(w.clone()));
    assert_eq!(w.children().last(), Some(&child));
    assert_eq!(
        filter(
            &dom.drain_events(),
            &[child_added.clone(), w.descendant_added_signal()]
        ),
        vec![
            (child_added, EventArgs::Instance(child.referent())),
            (
                w.descendant_added_signal(),
                EventArgs::Instance(child.referent())
            ),
        ]
    );

    let before = w.children().len();
    assert!(dom.new_instance_with_parent("Workspace", Some(&w)).is_err());
    assert!(dom.new_instance_with_parent("NotAClass", Some(&w)).is_err());
    assert_eq!(w.children().len(), before);
    assert!(dom.drain_events().is_empty());
}

#[test]
fn property_storage_and_parent_write_validation() {
    let dom = dom();
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    dom.drain_events();

    a.set_property("Health", Variant::Float64(10.0)).unwrap();
    assert_eq!(a.get_property("Health"), Some(Variant::Float64(10.0)));
    let events = dom.drain_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].signal(), &a.changed_signal());
    assert_eq!(events[0].args(), &EventArgs::Changed("Health".to_owned()));
    assert_eq!(events[1].signal(), &a.get_property_changed_signal("Health"));

    a.set_property("Health", Variant::Float64(10.0)).unwrap();
    assert!(dom.drain_events().is_empty());

    a.set_property("Parent", Variant::Ref(Some(b.referent())))
        .unwrap();
    assert_eq!(a.parent(), Some(b.clone()));
    assert_eq!(
        a.get_property("Parent"),
        Some(Variant::Ref(Some(b.referent())))
    );
    dom.drain_events();

    a.set_property("Parent", Variant::Ref(None)).unwrap();
    assert_eq!(a.parent(), None);
    dom.drain_events();

    assert!(matches!(
        a.set_property("Parent", Variant::Bool(true)),
        Err(DomError::InvalidPropertyType { .. })
    ));
    assert!(matches!(
        a.set_property("Name", Variant::Bool(true)),
        Err(DomError::InvalidPropertyType { .. })
    ));
    assert!(dom.drain_events().is_empty());

    let unknown = rbx_variant::Ref::new(9_999).expect("non-zero reference");
    assert_eq!(
        a.set_property("Parent", Variant::Ref(Some(unknown))),
        Err(DomError::UnknownReferent(unknown))
    );

    let other_dom = Dom::new(TestClasses);
    let foreign = other_dom.new_instance("Folder").unwrap();
    assert_eq!(a.set_parent(Some(&foreign)), Err(DomError::ForeignInstance));
    assert!(!a.is_descendant_of(&foreign));
}

#[test]
fn signals_are_distinct_across_trees() {
    let first = dom();
    let second = dom();
    let a = instance(&first, "Folder");
    let b = instance(&second, "Folder");
    assert_eq!(a.referent(), b.referent());
    assert_ne!(a.changed_signal(), b.changed_signal());
    assert_ne!(
        first.tag_added_signal("Enemy"),
        second.tag_added_signal("Enemy")
    );
}

#[test]
fn name_clipping_counts_unicode_scalar_values() {
    let dom = dom();
    let folder = instance(&dom, "Folder");
    folder.set_name(&"é".repeat(101)).unwrap();
    assert_eq!(folder.name(), "é".repeat(100));

    folder.set_name("").unwrap();
    assert_eq!(folder.name(), "");
}

#[test]
fn tag_lifetime_spans_all_tagged_instances() {
    let dom = dom();
    let game = dom.root();
    let workspace = game.get_service("Workspace").unwrap().unwrap();
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    a.set_parent(Some(&workspace)).unwrap();
    b.set_parent(Some(&workspace)).unwrap();
    a.add_tag("Shared").unwrap();
    b.add_tag("Shared").unwrap();
    dom.drain_events();

    a.destroy().unwrap();
    let events = dom.drain_events();
    assert_eq!(
        filter(
            &events,
            std::slice::from_ref(&dom.get_instance_removed_signal("Shared"))
        ),
        vec![(
            dom.get_instance_removed_signal("Shared"),
            EventArgs::Instance(a.referent())
        )]
    );
    assert!(
        events
            .iter()
            .all(|event| event.signal() != &dom.tag_removed_signal("Shared"))
    );
    assert!(dom.get_all_tags().contains(&"Shared".to_owned()));

    b.destroy().unwrap();
    let events = dom.drain_events();
    assert_deferred_once(&events, &dom.tag_removed_signal("Shared"));
    assert!(dom.get_all_tags().is_empty());
}

/// The emission observer runs mid-operation, in canonical order, and the
/// drained queue still records every occurrence.
#[test]
fn observer_runs_at_emission_point_with_mid_operation_state() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    a.set_parent(Some(&w)).unwrap();
    dom.drain_events();

    let hook_a = a.clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    dom.set_event_observer(Some(Rc::new(move |event: &Event| {
        let parent = hook_a.parent().map(|parent| parent.name());
        let entry = match event.signal().kind() {
            SignalKind::Destroying => "destroying",
            SignalKind::DescendantRemoving => "descendant-removing",
            SignalKind::ChildRemoved => "child-removed",
            SignalKind::AncestryChanged => "ancestry-changed",
            SignalKind::Changed => "changed",
            SignalKind::PropertyChanged(name) if name == "Parent" => "parent-changed",
            _ => return,
        };
        record.borrow_mut().push((entry.to_owned(), parent));
    })));

    a.destroy().unwrap();
    dom.set_event_observer(None);

    assert_eq!(
        *seen.borrow(),
        vec![
            ("destroying".to_owned(), Some("W".to_owned())),
            // The node is already out of W's child list, but the `Parent`
            // link itself flips after `ChildRemoved` is emitted.
            ("descendant-removing".to_owned(), Some("W".to_owned())),
            ("child-removed".to_owned(), Some("W".to_owned())),
            ("ancestry-changed".to_owned(), None),
            ("changed".to_owned(), None),
            ("parent-changed".to_owned(), None),
        ]
    );

    let events = dom.drain_events();
    let kinds: Vec<&SignalKind> = events.iter().map(|event| event.signal().kind()).collect();
    assert_eq!(
        kinds,
        vec![
            &SignalKind::Destroying,
            &SignalKind::DescendantRemoving,
            &SignalKind::ChildRemoved,
            &SignalKind::AncestryChanged,
            &SignalKind::Changed,
            &SignalKind::PropertyChanged("Parent".to_owned()),
        ]
    );
    assert_eq!(a.parent(), None);
}

/// A handler that changes the parent of the root being reparented during the
/// removal phase gets `ParentLocked`; the outer operation still completes.
#[test]
fn observer_parent_write_during_removal_is_rejected() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    a.set_parent(Some(&w)).unwrap();
    dom.drain_events();

    let hook_a = a.clone();
    let attempt = Rc::new(RefCell::new(None));
    let record = Rc::clone(&attempt);
    dom.set_event_observer(Some(Rc::new(move |event: &Event| {
        if event.signal().kind() == &SignalKind::DescendantRemoving
            && event.args() == &EventArgs::Instance(hook_a.referent())
        {
            *record.borrow_mut() = Some(hook_a.set_parent(None));
        }
    })));

    a.set_parent(None).unwrap();
    dom.set_event_observer(None);

    assert_eq!(*attempt.borrow(), Some(Err(DomError::ParentLocked)));
    assert_eq!(a.parent(), None);
    assert!(w.children().is_empty());
}

/// A handler that destroys the instance being destroyed is a silent no-op,
/// because that node's destroy step is already in progress.
#[test]
fn observer_destroy_during_destroying_is_idempotent() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    a.set_parent(Some(&w)).unwrap();
    dom.drain_events();

    let hook_a = a.clone();
    let calls = Rc::new(RefCell::new(0u32));
    let count = Rc::clone(&calls);
    dom.set_event_observer(Some(Rc::new(move |event: &Event| {
        if event.signal().kind() == &SignalKind::Destroying {
            *count.borrow_mut() += 1;
            hook_a.destroy().expect("nested destroy is a no-op");
        }
    })));

    a.destroy().unwrap();
    dom.set_event_observer(None);

    assert_eq!(*calls.borrow(), 1);
    assert_eq!(a.parent(), None);
    assert!(hook_children_empty(&w));
    let destroying = dom
        .drain_events()
        .into_iter()
        .filter(|event| event.signal().kind() == &SignalKind::Destroying)
        .count();
    assert_eq!(destroying, 1);
}

/// A child attached during a `Destroying` handler is not part of the destroy
/// snapshot, so it survives and stays parented to the destroyed instance.
#[test]
fn observer_child_added_during_destroying_survives() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    a.set_parent(Some(&w)).unwrap();
    let b = named(&dom, "Folder", "B");
    dom.drain_events();

    let hook_a = a.clone();
    let hook_b = b.clone();
    dom.set_event_observer(Some(Rc::new(move |event: &Event| {
        if event.signal().kind() == &SignalKind::Destroying {
            hook_b
                .set_parent(Some(&hook_a))
                .expect("a handler may add a child");
        }
    })));

    a.destroy().unwrap();
    dom.set_event_observer(None);

    assert_eq!(b.parent(), Some(a.clone()));
    assert_eq!(a.children(), vec![b.clone()]);
    // The added child was never destroyed: it can still be reparented.
    b.set_parent(None).unwrap();
    assert_eq!(b.parent(), None);
}

/// A handler that destroys a descendant during the removal phase does not
/// corrupt the outer move.
#[test]
fn observer_destroy_descendant_during_removal() {
    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    a.set_parent(Some(&w)).unwrap();
    b.set_parent(Some(&a)).unwrap();
    dom.drain_events();

    let hook_a = a.clone();
    let hook_b = b.clone();
    dom.set_event_observer(Some(Rc::new(move |event: &Event| {
        if event.signal().kind() == &SignalKind::DescendantRemoving
            && event.args() == &EventArgs::Instance(hook_a.referent())
        {
            hook_b.destroy().expect("a descendant may be destroyed");
        }
    })));

    a.set_parent(None).unwrap();
    dom.set_event_observer(None);

    assert_eq!(a.parent(), None);
    assert!(a.children().is_empty());
    assert_eq!(b.parent(), None);
    // The descendant is destroyed, so it cannot be reparented again.
    assert_eq!(b.set_parent(Some(&a)), Err(DomError::ParentLocked));
}

fn hook_children_empty(instance: &Instance) -> bool {
    instance.children().is_empty()
}

/// An observer that mutates the tree during every occurrence cannot corrupt
/// parent links, child lists or introduce a cycle.
#[test]
fn observer_adversarial_reentrancy_keeps_the_arena_consistent() {
    use std::collections::{HashMap, HashSet};

    let dom = dom();
    let w = named(&dom, "Folder", "W");
    let a = named(&dom, "Folder", "A");
    let b = named(&dom, "Folder", "B");
    let c = named(&dom, "Folder", "C");
    a.set_parent(Some(&w)).unwrap();
    b.set_parent(Some(&a)).unwrap();
    c.set_parent(Some(&a)).unwrap();
    let pool: Vec<Instance> = (0..4)
        .map(|index| named(&dom, "Folder", &format!("P{index}")))
        .collect();
    let mut by_ref: HashMap<rbx_variant::Ref, Instance> = HashMap::new();
    for instance in [&w, &a, &b, &c] {
        by_ref.insert(instance.referent(), instance.clone());
    }
    for instance in &pool {
        by_ref.insert(instance.referent(), instance.clone());
    }
    dom.drain_events();

    let step = Rc::new(RefCell::new(0usize));
    let counter = Rc::clone(&step);
    let handles = by_ref.clone();
    let targets: Vec<Instance> = pool.clone();
    let hook_a = a.clone();
    let hook_b = b.clone();
    dom.set_event_observer(Some(Rc::new(move |event: &Event| {
        let index = *counter.borrow();
        *counter.borrow_mut() += 1;
        if index > 120 {
            return;
        }
        let Some(args_instance) = (match event.args() {
            EventArgs::Instance(referent)
            | EventArgs::Ancestry {
                child: referent, ..
            } => handles.get(referent).cloned(),
            _ => None,
        }) else {
            return;
        };
        match index % 6 {
            0 => {
                let _ = args_instance.destroy();
            }
            1 => {
                let _ = hook_a.set_parent(Some(&targets[index % targets.len()]));
            }
            2 => {
                let _ = hook_b.set_parent(None);
            }
            3 => {
                let _ = args_instance.set_parent(Some(&hook_a));
            }
            4 => {
                let _ = hook_a.add_tag("Reentrant");
            }
            _ => {
                let _ = args_instance.add_tag("Reentrant");
            }
        }
    })));

    for index in 0..8 {
        let target = &pool[index % pool.len()];
        match index % 4 {
            0 => {
                let _ = a.set_parent(Some(target));
            }
            1 => {
                let _ = target.set_parent(Some(&w));
            }
            2 => {
                let _ = b.set_parent(Some(target));
            }
            _ => {
                let _ = a.set_parent(None);
            }
        }
    }
    let _ = a.destroy();
    let _ = w.destroy();
    dom.set_event_observer(None);

    let mut seen = HashSet::new();
    let mut all: Vec<Instance> = vec![w, a, b, c];
    all.extend(pool);
    for instance in &all {
        check_links(instance, &mut seen);
        if let Some(parent) = instance.parent() {
            assert!(
                parent
                    .children()
                    .iter()
                    .any(|child| child.referent() == instance.referent()),
                "parent does not list its child"
            );
        }
    }
    let root = dom.root();
    for tagged in dom.get_tagged("Reentrant") {
        assert!(
            tagged.is_descendant_of(&root),
            "tag membership contains a detached instance"
        );
    }
}

fn check_links(instance: &Instance, seen: &mut std::collections::HashSet<rbx_variant::Ref>) {
    assert!(
        seen.insert(instance.referent()),
        "cycle through {}",
        instance.name()
    );
    for child in instance.children() {
        assert_eq!(
            child.parent().as_ref().map(Instance::referent),
            Some(instance.referent())
        );
        check_links(&child, seen);
    }
    seen.remove(&instance.referent());
}
