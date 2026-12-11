//! Behavioural tests for `docs/spec/humanoid-character.md`.
//!
//! Every test drives the real `player::engine` host at the spec's 240 Hz
//! worldstep. Character methods go through the `rbx-script` character service
//! (or through a real server script when event order is the subject), so the
//! tests exercise the integration surface, not controller internals.

use player::engine::{self, CharacterConfig, Engine, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::{BrickColor, CFrame, Color3, Vector3};
use rbx_script::{CharacterService, ScriptContextKind, SignalEmission, SignalTarget};
use rbx_variant::{EnumValue, ProtectedString, Ref, Variant};

const DT: f64 = 1.0 / 240.0;
const EPS: f32 = 1.0e-4;

fn vec(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn get_f32(instance: &Instance, property: &str) -> f32 {
    match instance.get_property(property) {
        Some(Variant::Float32(value)) => value,
        Some(Variant::Float64(value)) => value as f32,
        other => panic!("{property} = {other:?}"),
    }
}

fn get_vec(instance: &Instance, property: &str) -> Vector3 {
    match instance.get_property(property) {
        Some(Variant::Vector3(value)) => value,
        other => panic!("{property} = {other:?}"),
    }
}

fn get_cframe(instance: &Instance) -> CFrame {
    match instance.get_property("CFrame") {
        Some(Variant::CFrame(value)) => value,
        other => panic!("CFrame = {other:?}"),
    }
}

fn position(instance: &Instance) -> Vector3 {
    get_cframe(instance).position()
}

fn get_ref(instance: &Instance, property: &str) -> Option<Ref> {
    match instance.get_property(property) {
        Some(Variant::Ref(referent)) => referent,
        _ => None,
    }
}

fn state(engine: &Engine, humanoid: &Instance) -> u32 {
    engine
        .characters()
        .borrow()
        .state_of(humanoid.referent())
        .expect("the controller tracks the character")
}

fn add_floor(dom: &Dom, top: f32) -> Instance {
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let floor = dom.create_for_load("Part").unwrap();
    set(&floor, "Name", Variant::String("Floor".to_owned()));
    set(&floor, "Anchored", Variant::Bool(true));
    set(&floor, "Size", Variant::Vector3(vec(500.0, 1.0, 500.0)));
    set(
        &floor,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, top - 0.5, 0.0)),
    );
    floor.set_parent(Some(&workspace)).unwrap();
    floor
}

fn add_script(dom: &Dom, name: &str, source: &str) -> Instance {
    let server = dom
        .root()
        .get_service("ServerScriptService")
        .unwrap()
        .unwrap();
    let script = dom.create_for_load("Script").unwrap();
    set(&script, "Name", Variant::String(name.to_owned()));
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    script.set_parent(Some(&server)).unwrap();
    script
}

struct Harness {
    engine: Engine,
    model: Instance,
    humanoid: Instance,
    root: Instance,
}

impl Harness {
    fn at(root_cframe: CFrame, source: Option<&str>) -> Self {
        let dom = Dom::new(engine::PlaceClasses::default());
        add_floor(&dom, 0.0);
        let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
        let model = engine::build_default_character_at(&dom, "Char", root_cframe).unwrap();
        model.set_parent(Some(&workspace)).unwrap();
        if let Some(source) = source {
            add_script(&dom, "CharacterProbe", source);
        }
        let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
        engine.boot();
        let _ = engine.take_output();
        let model = engine
            .context()
            .dom()
            .root()
            .get_service("Workspace")
            .unwrap()
            .unwrap()
            .find_first_child("Char", false)
            .unwrap();
        let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
        let root = model.find_first_child("HumanoidRootPart", false).unwrap();
        Self {
            engine,
            model,
            humanoid,
            root,
        }
    }

    fn resting(source: Option<&str>) -> Self {
        Self::at(CFrame::new(0.0, 3.0, 0.0), source)
    }

    fn advance(&mut self, steps: u64) {
        for _ in 0..steps {
            self.engine.advance(DT);
        }
    }

    fn warm(&mut self) {
        self.advance(1);
    }

    fn set(&mut self, property: &str, value: Variant) {
        self.engine
            .context_mut()
            .set_property(&self.humanoid, property, value)
            .unwrap_or_else(|error| panic!("write {property}: {error}"));
    }

    fn move_request(&mut self, direction: Vector3, camera: bool) {
        let humanoid = self.humanoid.referent();
        self.engine
            .characters()
            .borrow_mut()
            .humanoid_move(humanoid, direction, camera)
            .unwrap();
    }

    fn move_to(&mut self, location: Vector3) {
        let humanoid = self.humanoid.referent();
        self.engine
            .characters()
            .borrow_mut()
            .humanoid_move_to(humanoid, location, None)
            .unwrap();
    }

    fn take_damage(&mut self, amount: f32) -> Vec<SignalEmission> {
        let humanoid = self.humanoid.referent();
        self.engine
            .characters()
            .borrow_mut()
            .humanoid_take_damage(humanoid, amount)
            .unwrap()
    }

    fn change_state(&mut self, value: u32) -> Vec<SignalEmission> {
        let humanoid = self.humanoid.referent();
        self.engine
            .characters()
            .borrow_mut()
            .humanoid_change_state(humanoid, value)
            .unwrap()
    }

    fn move_velocity(&self) -> Vector3 {
        let humanoid = self.humanoid.referent();
        self.engine
            .characters()
            .borrow_mut()
            .humanoid_get_move_velocity(humanoid)
    }

    fn output(&mut self) -> Vec<String> {
        self.engine
            .take_output()
            .into_iter()
            .map(|record| record.text)
            .collect()
    }

    fn joint_names(&self) -> Vec<String> {
        self.model
            .descendants()
            .into_iter()
            .filter(|descendant| {
                descendant.is_a("JointInstance") || descendant.class_name() == "WeldConstraint"
            })
            .map(|descendant| descendant.name())
            .collect()
    }
}

fn advance_steps(engine: &mut Engine, steps: u64) {
    for _ in 0..steps {
        engine.advance(DT);
    }
}

fn signal_names(signals: &[SignalEmission]) -> Vec<&str> {
    signals
        .iter()
        .map(|signal| match &signal.target {
            SignalTarget::Named(name) => name.as_str(),
            SignalTarget::Changed { .. } => "Changed",
        })
        .collect()
}

// -- Rig -------------------------------------------------------------------

#[test]
fn rig_matches_the_spec_table() {
    let harness = Harness::resting(None);
    let sizes = [
        ("HumanoidRootPart", (2.0, 2.0, 1.0), (0.0, 3.0, 0.0)),
        ("Torso", (2.0, 2.0, 1.0), (0.0, 3.0, 0.0)),
        ("Head", (2.0, 1.0, 1.0), (0.0, 4.5, 0.0)),
        ("Left Arm", (1.0, 2.0, 1.0), (-1.5, 3.0, 0.0)),
        ("Right Arm", (1.0, 2.0, 1.0), (1.5, 3.0, 0.0)),
        ("Left Leg", (1.0, 2.0, 1.0), (-0.5, 1.0, 0.0)),
        ("Right Leg", (1.0, 2.0, 1.0), (0.5, 1.0, 0.0)),
    ];
    for (name, size, centre) in sizes {
        let part = harness.model.find_first_child(name, false).unwrap();
        assert_eq!(
            get_vec(&part, "Size"),
            vec(size.0, size.1, size.2),
            "{name}"
        );
        assert!(
            (position(&part) - vec(centre.0, centre.1, centre.2)).magnitude() < EPS,
            "{name} centre {:?}",
            position(&part)
        );
    }
    let torso = harness.model.find_first_child("Torso", false).unwrap();
    let head = harness.model.find_first_child("Head", false).unwrap();
    let left_arm = harness.model.find_first_child("Left Arm", false).unwrap();
    assert_eq!(
        match torso.get_property("Color") {
            Some(Variant::Color3(color)) => color,
            _ => panic!("no colour"),
        },
        Color3::new(0.18, 0.52, 0.48)
    );
    assert!(matches!(
        torso.get_property("CanCollide"),
        Some(Variant::Bool(true))
    ));
    assert!(matches!(
        head.get_property("CanCollide"),
        Some(Variant::Bool(true))
    ));
    assert!(matches!(
        left_arm.get_property("CanCollide"),
        Some(Variant::Bool(false))
    ));
    assert!(matches!(
        harness.root.get_property("CanCollide"),
        Some(Variant::Bool(false))
    ));
    assert_eq!(get_f32(&harness.root, "Transparency"), 1.0);
    assert_eq!(
        get_ref(&harness.humanoid, "RootPart"),
        Some(harness.root.referent())
    );
    assert_eq!(
        get_ref(&harness.model, "PrimaryPart"),
        Some(head.referent())
    );
    assert_eq!(
        harness.humanoid.get_property("RigType"),
        Some(Variant::Enum(EnumValue(0)))
    );
    let joints: Vec<(String, String, String)> = harness
        .model
        .descendants()
        .into_iter()
        .filter(|descendant| descendant.is_a("Motor6D"))
        .map(|joint| {
            let part0 =
                get_ref(&joint, "Part0").and_then(|r| harness.engine.context().dom().instance(r));
            let part1 =
                get_ref(&joint, "Part1").and_then(|r| harness.engine.context().dom().instance(r));
            (
                joint.name(),
                part0.map(|p| p.name()).unwrap_or_default(),
                part1.map(|p| p.name()).unwrap_or_default(),
            )
        })
        .collect();
    for expected in [
        ("RootJoint", "HumanoidRootPart", "Torso"),
        ("Neck", "Torso", "Head"),
        ("Left Shoulder", "Torso", "Left Arm"),
        ("Right Shoulder", "Torso", "Right Arm"),
        ("Left Hip", "Torso", "Left Leg"),
        ("Right Hip", "Torso", "Right Leg"),
    ] {
        assert!(
            joints.iter().any(|joint| joint.0 == expected.0
                && joint.1 == expected.1
                && joint.2 == expected.2),
            "joint {expected:?} in {joints:?}"
        );
    }
    let neck = harness
        .model
        .descendants()
        .into_iter()
        .find(|d| d.name() == "Neck")
        .unwrap();
    assert_eq!(
        match neck.get_property("C0") {
            Some(Variant::CFrame(cframe)) => cframe.position(),
            _ => panic!("no C0"),
        },
        vec(0.0, 1.0, 0.0)
    );
    assert_eq!(
        match neck.get_property("C1") {
            Some(Variant::CFrame(cframe)) => cframe.position(),
            _ => panic!("no C1"),
        },
        vec(0.0, -0.5, 0.0)
    );
    let visor = head.find_first_child("Visor", false).unwrap();
    assert_eq!(get_vec(&visor, "Size"), vec(0.6, 0.2, 0.05));
    assert!(matches!(
        visor.get_property("CanCollide"),
        Some(Variant::Bool(false))
    ));
    assert!(
        visor
            .children()
            .iter()
            .any(|child| child.class_name() == "WeldConstraint")
    );
}

#[test]
fn hip_height_moves_the_standing_root() {
    let mut harness = Harness::resting(None);
    harness.warm();
    assert!((position(&harness.root).y - 3.0).abs() < EPS);
    let head = harness.model.find_first_child("Head", false).unwrap();
    assert!((position(&head).y - 4.5).abs() < EPS);

    harness.set("HipHeight", Variant::Float32(0.5));
    harness.advance(1);
    assert!((position(&harness.root).y - 3.5).abs() < EPS);
    assert!((position(&head).y - 5.0).abs() < EPS);
    harness.set("HipHeight", Variant::Float32(1.0));
    harness.advance(1);
    assert!((position(&harness.root).y - 4.0).abs() < EPS);
}

#[test]
fn renamed_root_disables_motion_but_not_life() {
    let mut harness = Harness::resting(None);
    harness.warm();
    let root = harness.root.clone();
    root.set_name("Root").unwrap();
    harness.advance(1);
    assert_eq!(get_ref(&harness.humanoid, "RootPart"), None);
    harness.move_request(vec(0.0, 0.0, -1.0), false);
    harness.set("Jump", Variant::Bool(true));
    harness.advance(30);
    let position_after = position(&root);
    assert!(position_after.x.abs() < EPS);
    assert!(position_after.z.abs() < EPS);
    assert_ne!(state(&harness.engine, &harness.humanoid), 15);
}

#[test]
fn losing_the_neck_kills_only_when_required() {
    let mut harness = Harness::resting(None);
    harness.warm();
    let neck = harness
        .model
        .descendants()
        .into_iter()
        .find(|d| d.name() == "Neck")
        .unwrap();
    neck.destroy().unwrap();
    harness.advance(1);
    assert_eq!(state(&harness.engine, &harness.humanoid), 15);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);

    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("RequiresNeck", Variant::Bool(false));
    let neck = harness
        .model
        .descendants()
        .into_iter()
        .find(|d| d.name() == "Neck")
        .unwrap();
    neck.destroy().unwrap();
    harness.advance(1);
    assert_ne!(state(&harness.engine, &harness.humanoid), 15);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 100.0);
}

#[test]
fn r15_root_height_uses_half_the_root_size() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = dom.create_for_load("Model").unwrap();
    set(&model, "Name", Variant::String("R15".to_owned()));
    let part = |name: &str, size: Vector3, position: Vector3| {
        let part = dom.create_for_load("Part").unwrap();
        set(&part, "Name", Variant::String(name.to_owned()));
        set(&part, "Size", Variant::Vector3(size));
        set(
            &part,
            "CFrame",
            Variant::CFrame(CFrame::from_position(position)),
        );
        part.set_parent(Some(&model)).unwrap();
        part
    };
    let root = part("HumanoidRootPart", vec(2.0, 2.0, 1.0), vec(0.0, 3.0, 0.0));
    let upper = part("UpperTorso", vec(2.0, 2.0, 1.0), vec(0.0, 3.0, 0.0));
    let _lower = part("LowerTorso", vec(2.0, 1.0, 1.0), vec(0.0, 2.0, 0.0));
    let head = part("Head", vec(2.0, 1.0, 1.0), vec(0.0, 4.0, 0.0));
    let neck = dom.create_for_load("Motor6D").unwrap();
    set(&neck, "Name", Variant::String("Neck".to_owned()));
    set(&neck, "Part0", Variant::Ref(Some(upper.referent())));
    set(&neck, "Part1", Variant::Ref(Some(head.referent())));
    neck.set_parent(Some(&head)).unwrap();
    let humanoid = dom.create_for_load("Humanoid").unwrap();
    set(&humanoid, "RigType", Variant::Enum(EnumValue(1)));
    set(&humanoid, "HipHeight", Variant::Float32(2.0));
    humanoid.set_parent(Some(&model)).unwrap();
    set(&model, "PrimaryPart", Variant::Ref(Some(root.referent())));
    model.set_parent(Some(&workspace)).unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    advance_steps(&mut engine, 1);
    let root = model.find_first_child("HumanoidRootPart", false).unwrap();
    assert!(
        (position(&root).y - 3.0).abs() < 1.0e-3,
        "{:?}",
        position(&root)
    );
    assert_eq!(get_ref(&model, "PrimaryPart"), Some(root.referent()));
    assert_eq!(
        engine.characters().borrow().state_of(humanoid.referent()),
        Some(8)
    );
}

#[test]
fn mismatched_rig_type_kills() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("RigType", Variant::Enum(EnumValue(1)));
    harness.advance(1);
    assert_eq!(state(&harness.engine, &harness.humanoid), 15);
}

// -- Walking and MoveTo ----------------------------------------------------

#[test]
fn walk_vectors_match_the_spec() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.move_request(vec(0.0, 0.0, -1.0), false);
    harness.advance(1);
    assert!((position(&harness.root).z + 1.0 / 15.0).abs() < EPS);
    assert!((position(&harness.root).y - 3.0).abs() < EPS);
    assert_eq!(
        harness.humanoid.get_property("MoveDirection"),
        Some(Variant::Vector3(vec(0.0, 0.0, -1.0)))
    );
    harness.advance(59);
    assert!((position(&harness.root).z + 4.0).abs() < EPS);
    assert!((harness.move_velocity() - vec(0.0, 0.0, -16.0)).magnitude() < EPS);
    harness.advance(180);
    assert!((position(&harness.root).z + 16.0).abs() < EPS);
    harness.move_request(vec(0.0, 0.0, 0.0), false);
    harness.advance(10);
    assert!((position(&harness.root).z + 16.0).abs() < EPS);
    assert_eq!(
        harness.humanoid.get_property("MoveDirection"),
        Some(Variant::Vector3(Vector3::ZERO))
    );
    assert_eq!(harness.move_velocity(), Vector3::ZERO);

    let mut slow = Harness::resting(None);
    slow.warm();
    slow.set("WalkSpeed", Variant::Float32(8.0));
    slow.move_request(vec(0.0, 0.0, -1.0), false);
    slow.advance(120);
    assert!((position(&slow.root).z + 4.0).abs() < EPS);

    let mut diagonal = Harness::resting(None);
    diagonal.warm();
    diagonal.move_request(vec(1.0, 0.0, -1.0), false);
    diagonal.advance(240);
    let expected = vec(11.313708, 3.0, -11.313708);
    assert!(
        (position(&diagonal.root) - expected).magnitude() < 1.0e-3,
        "{:?}",
        position(&diagonal.root)
    );
    match diagonal.humanoid.get_property("MoveDirection") {
        Some(Variant::Vector3(direction)) => assert!(
            (direction
                - vec(
                    std::f32::consts::FRAC_1_SQRT_2,
                    0.0,
                    -std::f32::consts::FRAC_1_SQRT_2
                ))
            .magnitude()
                < EPS
        ),
        other => panic!("{other:?}"),
    }

    let mut stopped = Harness::resting(None);
    stopped.warm();
    stopped.set("WalkSpeed", Variant::Float32(0.0));
    stopped.move_request(vec(0.0, 0.0, -1.0), false);
    stopped.advance(240);
    assert!((position(&stopped.root) - vec(0.0, 3.0, 0.0)).magnitude() < EPS);
    assert_eq!(stopped.move_velocity(), Vector3::ZERO);
}

#[test]
fn camera_relative_move_uses_the_camera_yaw() {
    let mut harness = Harness::resting(None);
    let dom = harness.engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let camera = dom.create_for_load("Camera").unwrap();
    set(
        &camera,
        "CFrame",
        Variant::CFrame(CFrame::from_orientation(
            0.0,
            std::f32::consts::FRAC_PI_2,
            0.0,
        )),
    );
    camera.set_parent(Some(&workspace)).unwrap();
    set(
        &workspace,
        "CurrentCamera",
        Variant::Ref(Some(camera.referent())),
    );
    harness.warm();
    harness.move_request(vec(0.0, 0.0, -1.0), true);
    harness.advance(1);
    match harness.humanoid.get_property("MoveDirection") {
        Some(Variant::Vector3(direction)) => {
            assert!((direction - vec(-1.0, 0.0, 0.0)).magnitude() < EPS)
        }
        other => panic!("{other:?}"),
    }
    harness.advance(239);
    assert!(
        (position(&harness.root).x + 16.0).abs() < 1.0e-3,
        "{:?} dir {:?}",
        position(&harness.root),
        harness.humanoid.get_property("MoveDirection")
    );
}

#[test]
fn moveto_reaches_times_out_and_cancels() {
    let mut reached = Harness::resting(Some(
        "local hum = workspace.Char.Humanoid\nhum.MoveToFinished:Connect(function(r) print('move', r) end)\n",
    ));
    reached.warm();
    reached.move_to(vec(0.0, 0.0, -10.0));
    reached.advance(135);
    assert!((position(&reached.root).z + 9.0).abs() < 1.0e-3);
    reached.advance(20);
    assert!((position(&reached.root).z + 9.0).abs() < 1.0e-3);
    assert!(reached.output().iter().any(|line| line == "move true"));

    let mut timeout = Harness::resting(Some(
        "local hum = workspace.Char.Humanoid\nhum.MoveToFinished:Connect(function(r) print('move', r) end)\n",
    ));
    timeout.warm();
    timeout.move_to(vec(0.0, 0.0, -1000.0));
    timeout.advance(1920);
    assert!((position(&timeout.root).z + 128.0).abs() < 0.05);
    timeout.advance(20);
    assert!((position(&timeout.root).z + 128.0).abs() < 0.05);
    assert!(timeout.output().iter().any(|line| line == "move false"));

    let mut cancelled = Harness::resting(Some(
        r#"
local hum = workspace.Char.Humanoid
hum.MoveToFinished:Connect(function(r) print("move", r) end)
hum:MoveTo(Vector3.new(0, 0, -10))
for _ = 1, 10 do task.wait() end
hum:Move(Vector3.new(0, 0, 0))
"#,
    ));
    cancelled.advance(15);
    assert!(
        (position(&cancelled.root).z + 2.0 / 3.0).abs() < 1.0e-3,
        "{:?}",
        position(&cancelled.root)
    );
    cancelled.advance(10);
    assert!((position(&cancelled.root).z + 2.0 / 3.0).abs() < 1.0e-3);
    assert!(cancelled.output().iter().any(|line| line == "move false"));
}

#[test]
fn auto_rotate_turns_toward_the_move_direction() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.move_request(vec(1.0, 0.0, 0.0), false);
    harness.advance(38);
    let look = get_cframe(&harness.root).look_vector();
    assert!(
        (look - vec(1.0, 0.0, 0.0)).magnitude() < 1.0e-3,
        "look {look:?} pos {:?} state {:?} hp {} parent {:?} joint {:?}",
        position(&harness.root),
        state(&harness.engine, &harness.humanoid),
        get_f32(&harness.humanoid, "Health"),
        harness.model.parent().map(|p| p.name()),
        harness.joint_names()
    );
    harness.advance(202);
    assert!((position(&harness.root).x - 16.0).abs() < 1.0e-3);

    let mut fixed = Harness::resting(None);
    fixed.warm();
    fixed.set("AutoRotate", Variant::Bool(false));
    fixed.move_request(vec(1.0, 0.0, 0.0), false);
    fixed.advance(38);
    let look = get_cframe(&fixed.root).look_vector();
    assert!((look - vec(0.0, 0.0, -1.0)).magnitude() < EPS);
}

#[test]
fn half_step_is_climbed_and_a_higher_step_is_rejected() {
    let mut low = Harness::resting(None);
    let dom = low.engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let step = dom.create_for_load("Part").unwrap();
    set(&step, "Anchored", Variant::Bool(true));
    set(&step, "Size", Variant::Vector3(vec(2.0, 1.0, 4.0)));
    set(
        &step,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.0, -2.51)),
    );
    step.set_parent(Some(&workspace)).unwrap();
    low.warm();
    low.move_request(vec(0.0, 0.0, -1.0), false);
    low.advance(1);
    assert!(
        (position(&low.root).y - 3.5).abs() < 1.0e-3,
        "{:?}",
        position(&low.root)
    );

    let mut high = Harness::resting(None);
    let dom = high.engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let step = dom.create_for_load("Part").unwrap();
    set(&step, "Anchored", Variant::Bool(true));
    set(&step, "Size", Variant::Vector3(vec(2.0, 1.0, 4.0)));
    // Top at 0.75; the centre is 0.25.
    set(
        &step,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.25, -2.51)),
    );
    step.set_parent(Some(&workspace)).unwrap();
    high.warm();
    high.move_request(vec(0.0, 0.0, -1.0), false);
    high.advance(1);
    assert!(
        (position(&high.root).y - 3.0).abs() < 1.0e-3,
        "{:?}",
        position(&high.root)
    );
    assert_eq!(state(&high.engine, &high.humanoid), 8);
}

#[test]
fn steep_slopes_are_not_floors() {
    let mut steep = Harness::resting(None);
    steep.set("MaxSlopeAngle", Variant::Float32(30.0));
    let dom = steep.engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let slope = dom.create_for_load("Part").unwrap();
    set(&slope, "Anchored", Variant::Bool(true));
    set(&slope, "Size", Variant::Vector3(vec(40.0, 1.0, 40.0)));
    set(
        &slope,
        "CFrame",
        Variant::CFrame(
            CFrame::from_orientation(std::f32::consts::FRAC_PI_4, 0.0, 0.0) + vec(0.0, -0.36, 0.0),
        ),
    );
    slope.set_parent(Some(&workspace)).unwrap();
    steep.warm();
    steep.advance(1);
    assert_eq!(state(&steep.engine, &steep.humanoid), 5);
    assert_eq!(
        steep.humanoid.get_property("FloorMaterial"),
        Some(Variant::Enum(EnumValue(1792)))
    );

    let mut walkable = Harness::resting(None);
    let dom = walkable.engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let slope = dom.create_for_load("Part").unwrap();
    set(&slope, "Anchored", Variant::Bool(true));
    set(&slope, "Size", Variant::Vector3(vec(40.0, 1.0, 40.0)));
    set(
        &slope,
        "CFrame",
        Variant::CFrame(
            CFrame::from_orientation(std::f32::consts::FRAC_PI_4, 0.0, 0.0) + vec(0.0, -0.36, 0.0),
        ),
    );
    slope.set_parent(Some(&workspace)).unwrap();
    walkable.warm();
    walkable.advance(1);
    assert_ne!(state(&walkable.engine, &walkable.humanoid), 5);
    assert!(position(&walkable.root).y > 3.0);
}

// -- Jumping ---------------------------------------------------------------

#[test]
fn jump_power_apex_and_airtime_match() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("Jump", Variant::Bool(true));
    harness.advance(1);
    let step1 = position(&harness.root).y;
    assert!((step1 - 3.204927).abs() < 1.0e-4, "{step1}");
    assert!((get_vec(&harness.root, "AssemblyLinearVelocity").y - 49.1825).abs() < 1.0e-3);
    assert_eq!(state(&harness.engine, &harness.humanoid), 3);

    harness.advance(60);
    assert!((position(&harness.root).y - 9.267115).abs() < 1.0e-4);
    assert_eq!(state(&harness.engine, &harness.humanoid), 3);
    harness.advance(1);
    assert!((position(&harness.root).y - 9.26426).abs() < 1.0e-4);
    assert_eq!(state(&harness.engine, &harness.humanoid), 5);
    harness.advance(60);
    assert!((position(&harness.root).y - 3.0).abs() < EPS);
    assert_eq!(state(&harness.engine, &harness.humanoid), 7);
    harness.advance(24);
    assert_eq!(state(&harness.engine, &harness.humanoid), 8);
}

#[test]
fn jump_height_and_horizontal_travel_match() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("UseJumpPower", Variant::Bool(false));
    harness.set("JumpHeight", Variant::Float32(7.2));
    harness.move_request(vec(0.0, 0.0, -1.0), false);
    harness.set("Jump", Variant::Bool(true));
    harness.advance(65);
    assert!((position(&harness.root).y - 10.089296).abs() < 1.0e-4);
    harness.advance(65);
    assert!((position(&harness.root).y - 3.0).abs() < EPS);
    // 130 steps at 16 studs/s.
    assert!((position(&harness.root).z + 8.666667).abs() < 1.0e-3);
}

#[test]
fn jump_edge_cases() {
    let mut zero = Harness::resting(None);
    zero.warm();
    zero.set("JumpPower", Variant::Float32(0.0));
    zero.set("Jump", Variant::Bool(true));
    zero.advance(1);
    assert_eq!(state(&zero.engine, &zero.humanoid), 8);
    assert_eq!(
        zero.humanoid.get_property("Jump"),
        Some(Variant::Bool(false))
    );

    let mut no_gravity = Harness::resting(None);
    let dom = no_gravity.engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    set(&workspace, "Gravity", Variant::Float32(0.0));
    no_gravity.warm();
    no_gravity.set("Jump", Variant::Bool(true));
    no_gravity.advance(72);
    assert!((position(&no_gravity.root).y - 18.0).abs() < EPS);
    assert_eq!(state(&no_gravity.engine, &no_gravity.humanoid), 5);

    let mut capped = Harness::resting(None);
    capped.warm();
    capped.set("JumpPower", Variant::Float32(70.0));
    capped.set("Jump", Variant::Bool(true));
    capped.advance(72);
    assert_eq!(state(&capped.engine, &capped.humanoid), 5);
    assert!((get_vec(&capped.root, "AssemblyLinearVelocity").y - 11.14).abs() < 1.0e-2);
}

#[test]
fn jump_hold_repeats_only_after_landing() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("Jump", Variant::Bool(true));
    for _ in 0..130 {
        harness.set("Jump", Variant::Bool(true));
        harness.advance(1);
    }
    harness.advance(2);
    assert_eq!(state(&harness.engine, &harness.humanoid), 3);
    assert!(position(&harness.root).y > 3.1);

    let mut apex = Harness::resting(None);
    apex.warm();
    apex.set("Jump", Variant::Bool(true));
    apex.advance(62);
    assert_eq!(state(&apex.engine, &apex.humanoid), 5);
    let y = position(&apex.root).y;
    apex.set("Jump", Variant::Bool(true));
    apex.advance(2);
    assert!((position(&apex.root).y - y).abs() < 0.3);
    assert_ne!(state(&apex.engine, &apex.humanoid), 3);
}

#[test]
fn jump_enabled_flags_and_change_state() {
    let mut disabled = Harness::resting(None);
    disabled.warm();
    let signals = {
        let humanoid = disabled.humanoid.referent();
        disabled
            .engine
            .characters()
            .borrow_mut()
            .humanoid_set_state_enabled(humanoid, 3, false)
            .unwrap()
    };
    assert_eq!(signal_names(&signals), ["StateEnabledChanged"]);
    disabled.set("Jump", Variant::Bool(true));
    disabled.advance(1);
    assert_eq!(state(&disabled.engine, &disabled.humanoid), 8);
    assert_eq!(
        disabled.humanoid.get_property("Jump"),
        Some(Variant::Bool(false))
    );

    let mut forced = Harness::resting(None);
    forced.warm();
    let y = position(&forced.root).y;
    forced.change_state(3);
    forced.advance(1);
    assert_eq!(state(&forced.engine, &forced.humanoid), 7);
    assert!((position(&forced.root).y - y).abs() < 1.0e-3);
    forced.advance(24);
    assert_eq!(state(&forced.engine, &forced.humanoid), 8);
}

#[test]
fn seated_and_platform_jumps() {
    let mut seated = Harness::resting(None);
    seated.warm();
    seated.change_state(13);
    assert_eq!(
        seated.humanoid.get_property("Sit"),
        Some(Variant::Bool(true))
    );
    assert_eq!(state(&seated.engine, &seated.humanoid), 13);
    seated.set("Jump", Variant::Bool(true));
    seated.advance(1);
    assert_eq!(
        seated.humanoid.get_property("Sit"),
        Some(Variant::Bool(false))
    );
    assert_eq!(state(&seated.engine, &seated.humanoid), 3);
    assert!(position(&seated.root).y > 3.1);

    let mut platform = Harness::resting(None);
    platform.warm();
    platform.set("PlatformStand", Variant::Bool(true));
    platform.advance(1);
    assert_eq!(state(&platform.engine, &platform.humanoid), 14);
    platform.set("Jump", Variant::Bool(true));
    let y = position(&platform.root).y;
    platform.advance(1);
    assert_eq!(state(&platform.engine, &platform.humanoid), 14);
    assert!((position(&platform.root).y - y).abs() < 0.05);
    assert_eq!(
        platform.humanoid.get_property("Jump"),
        Some(Variant::Bool(false))
    );
}

// -- State machine ---------------------------------------------------------

#[test]
fn freefall_lands_and_recovers() {
    let mut harness = Harness::at(CFrame::new(0.0, 3.5, 0.0), None);
    harness.advance(17);
    assert_eq!(state(&harness.engine, &harness.humanoid), 7);
    harness.advance(24);
    assert_eq!(state(&harness.engine, &harness.humanoid), 8);
}

#[test]
fn falling_down_and_ragdoll_recover() {
    let mut falling = Harness::resting(None);
    falling.warm();
    falling.change_state(0);
    falling.advance(719);
    assert_eq!(state(&falling.engine, &falling.humanoid), 0);
    falling.advance(1);
    assert_eq!(state(&falling.engine, &falling.humanoid), 2);
    falling.advance(120);
    assert_eq!(state(&falling.engine, &falling.humanoid), 8);

    let mut ragdoll = Harness::resting(None);
    ragdoll.warm();
    ragdoll.change_state(1);
    ragdoll.advance(240);
    assert_eq!(state(&ragdoll.engine, &ragdoll.humanoid), 2);
    ragdoll.advance(120);
    assert_eq!(state(&ragdoll.engine, &ragdoll.humanoid), 8);
}

#[test]
fn seated_and_platform_stand_exit_when_cleared() {
    let mut seated = Harness::resting(None);
    seated.warm();
    seated.change_state(13);
    seated.set("Sit", Variant::Bool(false));
    seated.advance(1);
    assert_eq!(state(&seated.engine, &seated.humanoid), 8);

    let mut platform = Harness::resting(None);
    platform.warm();
    platform.set("PlatformStand", Variant::Bool(true));
    platform.advance(1);
    assert_eq!(state(&platform.engine, &platform.humanoid), 14);
    platform.set("PlatformStand", Variant::Bool(false));
    platform.advance(1);
    assert_eq!(state(&platform.engine, &platform.humanoid), 8);
    platform.change_state(14);
    assert_eq!(state(&platform.engine, &platform.humanoid), 8);
}

#[test]
fn change_state_rules_match_the_spec() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.change_state(18);
    harness.change_state(10);
    harness.change_state(11);
    assert_eq!(state(&harness.engine, &harness.humanoid), 8);

    harness.change_state(0);
    assert_eq!(state(&harness.engine, &harness.humanoid), 0);
    let humanoid = harness.humanoid.referent();
    harness
        .engine
        .characters()
        .borrow_mut()
        .humanoid_set_state_enabled(humanoid, 8, false)
        .unwrap();
    harness.change_state(8);
    assert_eq!(state(&harness.engine, &harness.humanoid), 0);

    let mut water = Harness::resting(None);
    water.warm();
    water.change_state(4);
    assert_eq!(state(&water.engine, &water.humanoid), 2);
    water.advance(120);
    assert_eq!(state(&water.engine, &water.humanoid), 8);
}

#[test]
fn evaluate_state_machine_off_freezes_locomotion_but_not_death() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("EvaluateStateMachine", Variant::Bool(false));
    harness.move_request(vec(0.0, 0.0, -1.0), false);
    harness.advance(30);
    assert!((position(&harness.root) - vec(0.0, 3.0, 0.0)).magnitude() < EPS);
    assert_eq!(state(&harness.engine, &harness.humanoid), 8);
    assert_eq!(
        harness.humanoid.get_property("MoveDirection"),
        Some(Variant::Vector3(vec(0.0, 0.0, -1.0)))
    );
    harness.set("Health", Variant::Float32(0.0));
    assert_eq!(state(&harness.engine, &harness.humanoid), 15);
}

#[test]
fn dead_state_disabled_keeps_health_zero_without_dying() {
    let mut harness = Harness::resting(Some(
        "local hum = workspace.Char.Humanoid\nhum.Died:Connect(function() print('died') end)\n",
    ));
    harness.warm();
    let humanoid = harness.humanoid.referent();
    harness
        .engine
        .characters()
        .borrow_mut()
        .humanoid_set_state_enabled(humanoid, 15, false)
        .unwrap();
    harness.set("Health", Variant::Float32(0.0));
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);
    assert_ne!(state(&harness.engine, &harness.humanoid), 15);
    harness.advance(2);
    assert!(!harness.output().iter().any(|line| line == "died"));
}

// -- Health and death ------------------------------------------------------

#[test]
fn damage_and_healing_events() {
    let mut harness = Harness::resting(None);
    harness.warm();
    let signals = harness.take_damage(30.0);
    assert_eq!(signal_names(&signals), ["HealthChanged"]);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 70.0);
    let signals = harness.take_damage(-50.0);
    assert_eq!(signal_names(&signals), ["HealthChanged"]);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 100.0);
    assert!(harness.take_damage(0.0).is_empty());
    assert!(harness.take_damage(-10.0).is_empty());
}

#[test]
fn death_event_order_and_joint_breaking() {
    let mut harness = Harness::resting(Some(
        r#"
local hum = workspace.Char.Humanoid
hum.HealthChanged:Connect(function(h) print("health", h) end)
hum.StateChanged:Connect(function(old, new) print("state", new.Name) end)
hum.Died:Connect(function() print("died") end)
"#,
    ));
    harness.warm();
    harness.set("Health", Variant::Float32(0.0));
    harness.advance(1);
    let output = harness.output();
    assert_eq!(output, ["health 0", "state Dead", "died"]);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);
    assert_eq!(state(&harness.engine, &harness.humanoid), 15);
    let motors = harness
        .model
        .descendants()
        .into_iter()
        .filter(|descendant| descendant.is_a("Motor6D"))
        .count();
    assert_eq!(motors, 0, "{:?}", harness.joint_names());
}

#[test]
fn take_damage_death_keeps_the_event_order() {
    let mut harness = Harness::resting(Some(
        r#"
local hum = workspace.Char.Humanoid
hum.HealthChanged:Connect(function(h) print("health", h) end)
hum.StateChanged:Connect(function(old, new) print("state", new.Name) end)
hum.Died:Connect(function() print("died") end)
for _ = 1, 2 do task.wait() end
hum:TakeDamage(150)
"#,
    ));
    harness.advance(3);
    assert_eq!(harness.output(), ["health 0", "state Dead", "died"]);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);
}

#[test]
fn max_health_clamps_health_and_dead_health_is_locked() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("MaxHealth", Variant::Float32(200.0));
    harness.set("Health", Variant::Float32(150.0));
    harness.set("MaxHealth", Variant::Float32(100.0));
    assert_eq!(get_f32(&harness.humanoid, "Health"), 100.0);
    harness.set("MaxHealth", Variant::Float32(0.0));
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);
    assert_eq!(state(&harness.engine, &harness.humanoid), 15);
    harness.set("Health", Variant::Float32(50.0));
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);
    assert_eq!(state(&harness.engine, &harness.humanoid), 15);
}

#[test]
fn forcefields_block_damage_from_character_and_root() {
    let mut harness = Harness::resting(None);
    harness.warm();
    let dom = harness.engine.context().dom();
    let forcefield = dom.create_for_load("ForceField").unwrap();
    forcefield.set_parent(Some(&harness.model)).unwrap();
    harness.take_damage(10.0);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 100.0);
    forcefield.set_parent(Some(&harness.root)).unwrap();
    harness.take_damage(10.0);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 100.0);
    forcefield.set_parent(None).unwrap();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    forcefield.set_parent(Some(&workspace)).unwrap();
    harness.take_damage(10.0);
    assert_eq!(get_f32(&harness.humanoid, "Health"), 90.0);
}

#[test]
fn break_joints_flag_controls_joint_destruction() {
    let mut harness = Harness::resting(None);
    harness.warm();
    harness.set("BreakJointsOnDeath", Variant::Bool(false));
    harness.take_damage(1000.0);
    harness.advance(1);
    assert!(
        harness
            .model
            .descendants()
            .into_iter()
            .any(|descendant| descendant.is_a("Motor6D"))
    );
    assert_eq!(get_f32(&harness.humanoid, "Health"), 0.0);

    let mut harness = Harness::resting(None);
    harness.warm();
    harness.take_damage(1000.0);
    harness.advance(1);
    assert!(
        !harness
            .model
            .descendants()
            .into_iter()
            .any(|descendant| descendant.is_a("Motor6D"))
    );
}

#[test]
fn humanoid_outside_workspace_dies_without_died() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let storage = dom.root().get_service("ServerStorage").unwrap().unwrap();
    let model = engine::build_default_character(&dom, "Stored").unwrap();
    model.set_parent(Some(&storage)).unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    let humanoid_ref = humanoid.referent();
    engine
        .context_mut()
        .set_property(&humanoid, "Health", Variant::Float32(0.0))
        .unwrap();
    assert_eq!(
        engine.characters().borrow().state_of(humanoid_ref),
        Some(15)
    );
    advance_steps(&mut engine, 2);
    assert_eq!(
        engine.characters().borrow().state_of(humanoid_ref),
        Some(15)
    );
}

// -- Lifecycle and spawning ------------------------------------------------

struct PlayerWorld {
    engine: Engine,
    dom: std::rc::Rc<Dom>,
    player: Instance,
}

fn player_world(auto_loads: bool, source: Option<&str>) -> PlayerWorld {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    if let Some(source) = source {
        add_script(&dom, "LifecycleProbe", source);
    }
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    // Set after construction so the materialised spec default does not win.
    set(&players, "CharacterAutoLoads", Variant::Bool(auto_loads));
    engine.boot();
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("P1", false)
        .unwrap();
    PlayerWorld {
        engine,
        dom,
        player,
    }
}

impl PlayerWorld {
    fn character(&self) -> Option<Instance> {
        get_ref(&self.player, "Character").and_then(|referent| self.dom.instance(referent))
    }

    fn root_of(&self, character: &Instance) -> Instance {
        character
            .find_first_child("HumanoidRootPart", false)
            .unwrap()
    }
}

#[test]
fn character_loads_at_a_spawn_and_starts_airborne() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Anchored", Variant::Bool(true));
    set(&spawn, "Size", Variant::Vector3(vec(1.0, 1.0, 1.0)));
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(10.0, 0.5, 0.0)),
    );
    spawn.set_parent(Some(&workspace)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    engine.advance(DT);
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("P1", false)
        .unwrap();
    let character = get_ref(&player, "Character")
        .and_then(|referent| dom.instance(referent))
        .unwrap();
    assert_eq!(character.parent().unwrap().class_name(), "Workspace");
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!((position(&root) - vec(10.0, 4.5, 0.0)).magnitude() < EPS);
    assert!((get_cframe(&root).look_vector() - vec(0.0, 0.0, -1.0)).magnitude() < EPS);
    let humanoid = character.find_first_child_of_class("Humanoid").unwrap();
    advance_steps(&mut engine, 1);
    assert_eq!(
        engine
            .characters()
            .borrow()
            .state_of(humanoid.referent())
            .unwrap(),
        5
    );
}

#[test]
fn no_spawn_uses_the_fallback_point() {
    let mut world = player_world(true, None);
    world.engine.advance(DT);
    let character = world.character().expect("character");
    let root = world.root_of(&character);
    assert!((position(&root) - vec(0.0, 100.0, 0.0)).magnitude() < EPS);
}

#[test]
fn character_auto_loads_false_and_explicit_load() {
    let mut world = player_world(false, None);
    advance_steps(&mut world.engine, 2);
    assert!(world.character().is_none());
    let player_ref = world.player.referent();
    world
        .engine
        .characters()
        .borrow_mut()
        .player_load_character(player_ref)
        .unwrap();
    advance_steps(&mut world.engine, 1);
    assert!(world.character().is_some());
}

#[test]
fn character_added_handlers_see_an_unparented_model() {
    let mut world = player_world(
        true,
        Some(
            r#"
local Players = game:GetService("Players")
local player = Players:GetChildren()[1]
player.CharacterAdded:Connect(function(character)
    print("added", character.Parent == nil, player.Character == character)
end)
"#,
        ),
    );
    advance_steps(&mut world.engine, 1);
    let output: Vec<String> = world
        .engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(output, ["added true true"]);
    let character = world.character().unwrap();
    assert_eq!(character.parent().unwrap().class_name(), "Workspace");
}

#[test]
fn load_character_removal_and_event_order() {
    let mut world = player_world(
        true,
        Some(
            r#"
local Players = game:GetService("Players")
local player = Players:GetChildren()[1]
player.CharacterRemoving:Connect(function() print("removing") end)
player.CharacterAdded:Connect(function(character)
    print("added", character.Parent == nil, player.Character == character)
end)
player.Changed:Connect(function(property)
    if property == "Character" then print("changed") end
end)
player.CharacterAppearanceLoaded:Connect(function() print("appearance") end)
for _ = 1, 4 do task.wait() end
player:LoadCharacterAsync()
"#,
        ),
    );
    advance_steps(&mut world.engine, 1); // first load
    advance_steps(&mut world.engine, 6); // script's wait then explicit load
    let output: Vec<String> = world
        .engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(
        output,
        [
            "added true true",
            "changed",
            "appearance",
            "removing",
            "added true true",
            "changed",
            "appearance"
        ]
    );
}

#[test]
fn backpack_and_playergui_are_cleared_by_load() {
    let mut world = player_world(true, None);
    let dome = world.dom.clone();
    let backpack = dome.create_for_load("Backpack").unwrap();
    backpack.set_parent(Some(&world.player)).unwrap();
    let item = dome.create_for_load("Folder").unwrap();
    item.set_parent(Some(&backpack)).unwrap();
    let gui = dome.create_for_load("PlayerGui").unwrap();
    gui.set_parent(Some(&world.player)).unwrap();
    let screen = dome.create_for_load("Folder").unwrap();
    screen.set_parent(Some(&gui)).unwrap();
    advance_steps(&mut world.engine, 1);
    assert!(backpack.children().is_empty());
    assert!(gui.children().is_empty());
    assert!(world.character().is_some());
}

#[test]
fn respawn_time_removes_and_reloads() {
    let mut world = player_world(
        true,
        Some(
            r#"
local Players = game:GetService("Players")
local player = Players:GetChildren()[1]
player.CharacterRemoving:Connect(function() print("removing") end)
player.CharacterAdded:Connect(function() print("added") end)
"#,
        ),
    );
    advance_steps(&mut world.engine, 1);
    let old = world.character().unwrap();
    let old_ref = old.referent();
    let humanoid = old.find_first_child_of_class("Humanoid").unwrap();
    world
        .engine
        .context_mut()
        .set_property(&humanoid, "Health", Variant::Float32(0.0))
        .unwrap();
    advance_steps(&mut world.engine, 1199);
    assert_eq!(world.character().map(|c| c.referent()), Some(old_ref));
    advance_steps(&mut world.engine, 2);
    let new = world.character().unwrap();
    assert_ne!(new.referent(), old_ref);
    let output: Vec<String> = world
        .engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(output, ["added", "removing", "added"]);
}

#[test]
fn respawn_time_zero_loads_on_the_next_tick() {
    let mut world = player_world(true, None);
    let players = world.dom.root().get_service("Players").unwrap().unwrap();
    set(&players, "RespawnTime", Variant::Float32(0.0));
    advance_steps(&mut world.engine, 1);
    let old = world.character().unwrap();
    let humanoid = old.find_first_child_of_class("Humanoid").unwrap();
    world
        .engine
        .context_mut()
        .set_property(&humanoid, "Health", Variant::Float32(0.0))
        .unwrap();
    advance_steps(&mut world.engine, 1);
    let new = world.character().unwrap();
    assert_ne!(new.referent(), old.referent());
}

#[test]
fn spawn_size_spreads_over_the_central_quarter() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Anchored", Variant::Bool(true));
    set(&spawn, "Size", Variant::Vector3(vec(10.0, 1.0, 10.0)));
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    spawn.set_parent(Some(&workspace)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine
        .characters()
        .borrow_mut()
        .set_random_samples([0.5, 0.0, 1.0]);
    engine.boot();
    engine.advance(DT);
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("P1", false)
        .unwrap();
    let character = get_ref(&player, "Character")
        .and_then(|referent| dom.instance(referent))
        .unwrap();
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!(
        (position(&root) - vec(-2.5, 4.5, -2.5)).magnitude() < 1.0e-3,
        "{:?}",
        position(&root)
    );
}

#[test]
fn spawn_rng_index_selects_from_the_ordered_candidates() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    for (name, x) in [("SpawnA", 10.0), ("SpawnB", -10.0)] {
        let spawn = dom.create_for_load("SpawnLocation").unwrap();
        set(&spawn, "Name", Variant::String(name.to_owned()));
        set(&spawn, "Anchored", Variant::Bool(true));
        set(&spawn, "Size", Variant::Vector3(vec(1.0, 1.0, 1.0)));
        set(&spawn, "CFrame", Variant::CFrame(CFrame::new(x, 0.5, 0.0)));
        spawn.set_parent(Some(&workspace)).unwrap();
    }
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.characters().borrow_mut().set_random_samples([0.1]);
    engine.boot();
    engine.advance(DT);
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("P1", false)
        .unwrap();
    let character = get_ref(&player, "Character")
        .and_then(|referent| dom.instance(referent))
        .unwrap();
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!(
        (position(&root).x - 10.0).abs() < 1.0e-3,
        "{:?}",
        position(&root)
    );
}

#[test]
fn spawn_yaw_places_the_character_facing_the_spawn_front() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Anchored", Variant::Bool(true));
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::from_orientation(
            0.0,
            std::f32::consts::FRAC_PI_2,
            0.0,
        )),
    );
    spawn.set_parent(Some(&workspace)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    engine.advance(DT);
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("P1", false)
        .unwrap();
    let character = get_ref(&player, "Character")
        .and_then(|referent| dom.instance(referent))
        .unwrap();
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!((get_cframe(&root).look_vector() - vec(-1.0, 0.0, 0.0)).magnitude() < 1.0e-3);
}

#[test]
fn spawn_forcefield_lifetime_and_zero_duration() {
    let mut world = spawn_world(10);
    world.engine.advance(DT);
    let character = world.character().unwrap();
    let forcefield = character
        .children()
        .into_iter()
        .find(|child| child.class_name() == "ForceField")
        .expect("spawn forcefield");
    assert_eq!(forcefield.name(), "ForceField");
    for _ in 0..2400 {
        world.engine.advance(DT);
    }
    assert!(
        character
            .children()
            .into_iter()
            .all(|child| child.class_name() != "ForceField")
    );

    let mut world = spawn_world(0);
    world.engine.advance(DT);
    let character = world.character().unwrap();
    assert!(
        character
            .children()
            .into_iter()
            .all(|child| child.class_name() != "ForceField")
    );
}

struct SpawnWorld {
    engine: Engine,
    dom: std::rc::Rc<Dom>,
    player_ref: Ref,
}

impl SpawnWorld {
    fn character(&self) -> Option<Instance> {
        let players = self.dom.root().get_service("Players").unwrap().unwrap();
        let player = players
            .children()
            .into_iter()
            .find(|p| p.referent() == self.player_ref)?;
        get_ref(&player, "Character").and_then(|referent| self.dom.instance(referent))
    }
}

fn spawn_world(duration: i32) -> SpawnWorld {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Anchored", Variant::Bool(true));
    set(&spawn, "Size", Variant::Vector3(vec(5.0, 1.0, 5.0)));
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    set(&spawn, "Duration", Variant::Int32(duration));
    spawn.set_parent(Some(&workspace)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    let player_ref = player.referent();
    let dom = engine.context().dom();
    SpawnWorld {
        engine,
        dom,
        player_ref,
    }
}

#[test]
fn disabled_and_team_restricted_spawns_fall_back() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let disabled = dom.create_for_load("SpawnLocation").unwrap();
    set(&disabled, "Anchored", Variant::Bool(true));
    set(&disabled, "Enabled", Variant::Bool(false));
    set(
        &disabled,
        "CFrame",
        Variant::CFrame(CFrame::new(10.0, 0.5, 0.0)),
    );
    disabled.set_parent(Some(&workspace)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    set(
        &player,
        "TeamColor",
        Variant::BrickColor(BrickColor::from_name("Bright blue").unwrap()),
    );
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    engine.advance(DT);
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("P1", false)
        .unwrap();
    let character = get_ref(&player, "Character")
        .and_then(|referent| dom.instance(referent))
        .unwrap();
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!((position(&root) - vec(0.0, 100.0, 0.0)).magnitude() < EPS);

    // A neutral spawn is eligible for a blue player; a red non-neutral one is
    // not.
    let mut neutral = spawn_world_with_team(true, true, "Bright blue");
    neutral.engine.advance(DT);
    let character = neutral.character().unwrap();
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!((position(&root).y - 4.5).abs() < EPS);

    let mut restricted = spawn_world_with_team(false, true, "Bright blue");
    restricted.engine.advance(DT);
    let character = restricted.character().unwrap();
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .unwrap();
    assert!(
        (position(&root).y - 100.0).abs() < EPS,
        "{:?}",
        position(&root)
    );
}

fn spawn_world_with_team(neutral: bool, red_spawn: bool, player_color: &str) -> SpawnWorld {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Anchored", Variant::Bool(true));
    set(&spawn, "Neutral", Variant::Bool(neutral));
    set(
        &spawn,
        "TeamColor",
        Variant::BrickColor(
            BrickColor::from_name(if red_spawn {
                "Bright red"
            } else {
                "Bright blue"
            })
            .unwrap(),
        ),
    );
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    spawn.set_parent(Some(&workspace)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("P1".to_owned()));
    set(
        &player,
        "TeamColor",
        Variant::BrickColor(BrickColor::from_name(player_color).unwrap()),
    );
    player.set_parent(Some(&players)).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(true));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    let player_ref = player.referent();
    let dom = engine.context().dom();
    SpawnWorld {
        engine,
        dom,
        player_ref,
    }
}

#[test]
fn team_auto_assignment_picks_the_smallest_team() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom, 0.0);
    let teams = dom.root().get_service("Teams").unwrap().unwrap();
    let red = dom.create_for_load("Team").unwrap();
    set(&red, "Name", Variant::String("Red".to_owned()));
    set(
        &red,
        "TeamColor",
        Variant::BrickColor(BrickColor::from_name("Bright red").unwrap()),
    );
    set(&red, "AutoAssignable", Variant::Bool(true));
    red.set_parent(Some(&teams)).unwrap();
    let blue = dom.create_for_load("Team").unwrap();
    set(&blue, "Name", Variant::String("Blue".to_owned()));
    set(
        &blue,
        "TeamColor",
        Variant::BrickColor(BrickColor::from_name("Bright blue").unwrap()),
    );
    set(&blue, "AutoAssignable", Variant::Bool(true));
    blue.set_parent(Some(&teams)).unwrap();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let make = |name: &str, team: Option<&Instance>| {
        let player = dom.create_for_load("Player").unwrap();
        set(&player, "Name", Variant::String(name.to_owned()));
        if let Some(team) = team {
            set(&player, "Team", Variant::Ref(Some(team.referent())));
        }
        player.set_parent(Some(&players)).unwrap();
        player
    };
    make("A1", Some(&red));
    make("A2", Some(&red));
    make("B1", Some(&blue));
    let joining = make("Joining", None);
    set(&players, "CharacterAutoLoads", Variant::Bool(false));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    engine.advance(DT);
    assert_eq!(
        get_ref(&joining, "Team"),
        Some(blue.referent()),
        "the smallest team wins"
    );
}

// -- Session ---------------------------------------------------------------

#[test]
fn session_client_sees_its_replicated_character() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let starter_player = dom.root().get_service("StarterPlayer").unwrap().unwrap();
    let starter_scripts = dom.create_for_load("StarterPlayerScripts").unwrap();
    starter_scripts.set_parent(Some(&starter_player)).unwrap();
    let script = dom.create_for_load("LocalScript").unwrap();
    set(&script, "Name", Variant::String("ClientProbe".to_owned()));
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
local Players = game:GetService("Players")
for _ = 1, 30 do task.wait() end
local character = Players.LocalPlayer.Character
print("client", character ~= nil, character and character.Name,
      character and character:FindFirstChild("Humanoid") ~= nil)
"#
            .to_owned(),
        )),
    );
    script.set_parent(Some(&starter_scripts)).unwrap();
    let mut session = Session::new(dom, 1, 1.0 / 60.0).unwrap();
    session.run(40);
    let output: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(output, ["client true Player1 true"]);
    assert!(session.take_errors().is_empty());
}

#[test]
fn session_character_added_fires_before_workspace_parenting() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_script(
        &dom,
        "LifecycleProbe",
        r#"
local Players = game:GetService("Players")
Players.PlayerAdded:Connect(function(player)
    player.CharacterAdded:Connect(function(character)
        print("added", character.Parent == nil, player.Character == character)
    end)
end)
"#,
    );
    let mut session = Session::new(dom, 1, 1.0 / 60.0).unwrap();
    session.advance();
    let output: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(output, ["added true true"]);
}

#[test]
fn character_config_is_exported() {
    let config = CharacterConfig::default();
    assert_eq!(config.step_height, 0.5);
    assert_eq!(config.auto_rotate_rate, 10.0);
    assert_eq!(config.move_to_timeout, 8.0);
    assert_eq!(config.spawn_drop, 0.5);
}
