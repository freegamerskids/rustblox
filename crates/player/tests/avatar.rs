//! Avatar appearance, rig assembly and `HumanoidDescription` tests.
//!
//! These cover the parts of `docs/spec/humanoid-character.md` 3.9 and 3.15
//! that do not need the network: the native rig topology, the scale and
//! attachment math, the description fields, and the script-facing methods
//! against a seeded avatar host. The live fetch is a separate `#[ignore]`d
//! test at the bottom.

use std::rc::Rc;

use player::engine::{self, AvatarAppearance, AvatarAsset, AvatarConfig, AvatarHost, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::{BrickColor, CFrame, Color3, Vector3};
use rbx_script::{DescriptionFields, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const EPS: f32 = 1.0e-3;

fn vec(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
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

fn add_floor(dom: &Dom) {
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let floor = dom.create_for_load("Part").unwrap();
    set(&floor, "Name", Variant::String("Floor".to_owned()));
    set(&floor, "Anchored", Variant::Bool(true));
    set(&floor, "Size", Variant::Vector3(vec(500.0, 1.0, 500.0)));
    set(
        &floor,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, -0.5, 0.0)),
    );
    floor.set_parent(Some(&workspace)).unwrap();
}

fn add_script(dom: &Dom, name: &str, source: &str) {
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
}

/// A seeded appearance: R15, custom colours, a face, a shirt and a hat.
fn seeded_appearance(user_id: i64) -> AvatarAppearance {
    AvatarAppearance {
        user_id,
        rig_type: 1,
        scales: [0.0, 1.0, 1.0, 0.0, 1.0, 1.0],
        colors: [
            Color3::new(0.1, 0.2, 0.3),
            Color3::new(0.4, 0.5, 0.6),
            Color3::new(0.7, 0.1, 0.1),
            Color3::new(0.1, 0.7, 0.1),
            Color3::new(0.1, 0.1, 0.7),
            Color3::new(0.9, 0.9, 0.1),
        ],
        brick_colors: [None; 6],
        assets: vec![
            AvatarAsset {
                id: 500,
                asset_type: 18,
                name: "Face".to_owned(),
            },
            AvatarAsset {
                id: 501,
                asset_type: 11,
                name: "Shirt".to_owned(),
            },
            AvatarAsset {
                id: 502,
                asset_type: 8,
                name: "Hat".to_owned(),
            },
        ],
        default_shirt: false,
        default_pants: false,
        emotes: vec![("Hello".to_owned(), 611, 1)],
    }
}

fn avatar_host(user_id: i64) -> AvatarHost {
    let mut host = AvatarHost::with_api(
        AvatarConfig::new(
            false,
            std::env::temp_dir().join("rustblox-avatar-test-cache"),
        ),
        Rc::new(NoNetwork),
    );
    host.set_identity(Some(user_id));
    host.seed_appearance(seeded_appearance(user_id));
    host
}

/// A transport that returns one fixed status for every request.
#[derive(Debug)]
struct FixedStatus {
    status: u16,
    urls: std::cell::RefCell<Vec<String>>,
}

impl engine::AvatarApi for FixedStatus {
    fn get(&self, url: &str) -> Result<engine::avatar::ApiResponse, String> {
        self.urls.borrow_mut().push(url.to_owned());
        Ok(engine::avatar::ApiResponse {
            status: self.status,
            bytes: Vec::new(),
        })
    }
}

#[derive(Debug)]
struct NoNetwork;

impl engine::AvatarApi for NoNetwork {
    fn get(&self, url: &str) -> Result<engine::avatar::ApiResponse, String> {
        Err(format!("the avatar test must not fetch {url}"))
    }
}

/// The local position of a part's `NeckRigAttachment`.
fn neck_socket(part: &Instance) -> Vector3 {
    part.children()
        .into_iter()
        .find(|child| child.name() == "NeckRigAttachment")
        .map(|child| get_cframe(&child).position())
        .unwrap_or(Vector3::ZERO)
}

/// Finds a descendant of `model` by name.
fn part(model: &Instance, name: &str) -> Instance {
    model
        .descendants()
        .into_iter()
        .find(|descendant| descendant.name() == name && descendant.is_a("BasePart"))
        .unwrap_or_else(|| panic!("{name} is not in the model"))
}

#[test]
fn the_native_r15_rig_has_the_standard_joint_topology() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let model = engine::avatar::native_r15_rig(&dom, "Rig").unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    assert_eq!(
        humanoid.get_property("RigType"),
        Some(Variant::Enum(EnumValue(1)))
    );
    let joints: Vec<Instance> = model
        .descendants()
        .into_iter()
        .filter(|descendant| descendant.class_name() == "Motor6D")
        .collect();
    assert_eq!(
        joints.len(),
        15,
        "the standard R15 rig has fifteen Motor6Ds"
    );
    let names: Vec<String> = joints.iter().map(Instance::name).collect();
    for expected in [
        "Root",
        "Waist",
        "Neck",
        "LeftShoulder",
        "LeftElbow",
        "LeftWrist",
        "RightShoulder",
        "RightElbow",
        "RightWrist",
        "LeftHip",
        "LeftKnee",
        "LeftAnkle",
        "RightHip",
        "RightKnee",
        "RightAnkle",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "{expected} joint"
        );
    }
    // The neck socket is shared by the torso and the head.
    let upper = part(&model, "UpperTorso");
    let neck = neck_socket(&upper);
    assert!((neck - Vector3::new(0.0, 0.8, 0.0)).magnitude() <= EPS);
    // Rebuilding is idempotent.
    assert!(!engine::avatar::build_rig_from_attachments(&dom, &model).unwrap());
    let again = model
        .descendants()
        .into_iter()
        .filter(|descendant| descendant.class_name() == "Motor6D")
        .count();
    assert_eq!(again, 15);
}

#[test]
fn height_scale_doubles_the_body_and_keeps_the_joints_connected() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let model = engine::avatar::native_r15_rig(&dom, "Rig").unwrap();
    let head = part(&model, "Head");
    let upper = part(&model, "UpperTorso");
    assert!((get_cframe(&head).position().y - 2.15).abs() <= EPS);
    // [bodyType, depth, height, proportion, width, head]
    engine::avatar::rescale_rig(&dom, &model, &[0.0, 1.0, 2.0, 0.0, 1.0, 1.0]).unwrap();
    let size = get_vec(&upper, "Size");
    assert!((size.y - 3.2).abs() <= EPS, "upper torso height {}", size.y);
    assert!(
        (get_cframe(&upper).position().y - 2.05).abs() <= EPS,
        "upper torso at {}",
        get_cframe(&upper).position().y
    );
    assert!(
        (get_cframe(&head).position().y - 4.15).abs() <= EPS,
        "head at {}",
        get_cframe(&head).position().y
    );
    // The head keeps its size under a body-only height scale.
    assert!((get_vec(&head, "Size").y - 1.0).abs() <= EPS);
    // The waist socket moved with the lower torso.
    let waist = upper
        .children()
        .into_iter()
        .find(|child| child.name() == "WaistRigAttachment")
        .unwrap();
    assert!(
        (get_cframe(&waist).position().y + 1.6).abs() <= EPS,
        "waist socket {}",
        get_cframe(&waist).position().y
    );
}

#[test]
fn description_colours_land_on_the_named_parts() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let model = engine::avatar::native_r6_rig(&dom, "Rig").unwrap();
    let colors = [
        Color3::new(1.0, 0.0, 0.0),
        Color3::new(0.0, 1.0, 0.0),
        Color3::new(0.0, 0.0, 1.0),
        Color3::new(0.2, 0.2, 0.2),
        Color3::new(0.3, 0.4, 0.5),
        Color3::new(0.6, 0.7, 0.8),
    ];
    engine::avatar::apply_colors(&dom, &model, &colors).unwrap();
    assert_eq!(
        part(&model, "Head").get_property("Color"),
        Some(Variant::Color3(colors[0]))
    );
    assert_eq!(
        part(&model, "Torso").get_property("Color"),
        Some(Variant::Color3(colors[1]))
    );
    assert_eq!(
        part(&model, "Left Arm").get_property("Color"),
        Some(Variant::Color3(colors[2]))
    );
    let arm = part(&model, "Left Arm");
    assert_eq!(
        arm.get_property("BrickColor"),
        Some(Variant::BrickColor(BrickColor::closest_color(colors[2])))
    );
}

#[test]
fn legacy_asset_urls_canonicalise_to_asset_ids() {
    assert_eq!(
        engine::avatar::asset_reference("http://www.roblox.com/asset/?id=12345").as_deref(),
        Some("rbxassetid://12345")
    );
    assert_eq!(
        engine::avatar::asset_reference("https://assetdelivery.roblox.com/v1/asset/?id=777")
            .as_deref(),
        Some("rbxassetid://777")
    );
    assert_eq!(
        engine::avatar::asset_reference("rbxassetid://0042").as_deref(),
        Some("rbxassetid://0042")
    );
    assert_eq!(
        engine::avatar::asset_reference("rbxasset://textures/face.png"),
        None
    );
}

#[test]
fn the_server_spawns_the_nominated_players_avatar() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("AvatarUser".to_owned()));
    set(&player, "UserId", Variant::Int64(42));
    player.set_parent(Some(&players)).unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.set_avatar_host(avatar_host(42));
    engine.boot();
    engine.advance(1.0 / 60.0);
    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("AvatarUser", false)
        .unwrap();
    let referent = match player.get_property("Character") {
        Some(Variant::Ref(Some(referent))) => referent,
        other => panic!("Character = {other:?}"),
    };
    let model = dom.instance(referent).unwrap();
    // R15 topology with the seeded colours and clothing.
    let upper = part(&model, "UpperTorso");
    assert_eq!(
        upper.get_property("Color"),
        Some(Variant::Color3(seeded_appearance(42).colors[1]))
    );
    assert_eq!(
        part(&model, "LeftHand").get_property("Color"),
        Some(Variant::Color3(seeded_appearance(42).colors[2]))
    );
    let shirt = model
        .find_first_child_of_class("Shirt")
        .expect("the seeded shirt instance");
    assert_eq!(
        shirt.get_property("ShirtTemplate"),
        Some(Variant::ContentId(rbx_variant::ContentId(
            "rbxassetid://501".to_owned()
        )))
    );
    // The face decal names the description's face asset.
    let face = part(&model, "Head")
        .children()
        .into_iter()
        .find(|child| child.name() == "face")
        .unwrap();
    assert_eq!(
        face.get_property("Texture"),
        Some(Variant::ContentId(rbx_variant::ContentId(
            "rbxassetid://500".to_owned()
        )))
    );
    // The applied description is observable.
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let description = {
        use rbx_script::CharacterService;
        let characters = engine.characters();
        let mut characters = characters.borrow_mut();
        characters
            .humanoid_applied_description(humanoid.referent())
            .unwrap()
            .expect("an applied description")
    };
    assert_eq!(description.colors, seeded_appearance(42).colors);
    assert_eq!(description.clothing[0], 501);
}

#[test]
fn avatar_api_refusals_are_typed() {
    let root = std::env::temp_dir().join(format!("rbx-avatar-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (status, kind) in [
        (401, engine::avatar::AvatarErrorKind::Unauthorized),
        (403, engine::avatar::AvatarErrorKind::Forbidden),
    ] {
        let api = std::rc::Rc::new(FixedStatus {
            status,
            urls: std::cell::RefCell::new(Vec::new()),
        });
        let mut host = AvatarHost::with_api(
            AvatarConfig::new(true, root.join(format!("cache-{status}"))),
            api.clone(),
        );
        host.set_identity(Some(42));
        let error = host.appearance(42).expect_err("a refusal is an error");
        assert_eq!(error.kind(), kind, "status {status}");
        assert!(error.message().contains("avatar API refused user 42"));
        assert_eq!(
            api.urls.borrow().as_slice(),
            ["https://avatar.roblox.com/v2/avatar/users/42/avatar"],
            "the fetch goes to the documented avatar host"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_description_methods_round_trip_and_yield_field_values() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    add_script(
        &dom,
        "AvatarProbe",
        r#"
local Players = game:GetService("Players")
local description = Players:GetHumanoidDescriptionFromUserId(42)
print(description.Shirt, description.HeadColor.R, description.HeightScale)
print(description:GetEmotes().Hello[1])
print(description:GetEquippedEmotes()[1].Slot, description:GetEquippedEmotes()[1].Name)
local made = Players:CreateHumanoidModelFromDescription(description, Enum.HumanoidRigType.R15)
print(made:FindFirstChildOfClass("Humanoid") ~= nil, made:FindFirstChild("UpperTorso") ~= nil)
local info = Players:GetCharacterAppearanceInfoAsync(42)
print(info.playerAvatarType, info.assets[1].assetType.name, info.scales.head)
local humanoid = Instance.new("Humanoid")
print(humanoid:GetAppliedDescription() == nil)
"#,
    );
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.set_avatar_host(avatar_host(42));
    engine.boot();
    engine.advance(1.0 / 60.0);
    let lines = engine.take_output();
    let printed: Vec<&str> = lines
        .iter()
        .filter(|record| record.kind == rbx_script::OutputKind::Print)
        .map(|record| record.text.as_str())
        .collect();
    assert!(
        printed
            .iter()
            .any(|line| line.contains("501") && line.contains("0.1")),
        "{printed:?}"
    );
    assert!(printed.iter().any(|line| line == &"611"), "{printed:?}");
    assert!(
        printed
            .iter()
            .any(|line| line.split_whitespace().collect::<Vec<_>>() == ["1", "Hello"]),
        "{printed:?}"
    );
    assert!(
        printed
            .iter()
            .any(|line| line.split_whitespace().collect::<Vec<_>>() == ["true", "true"]),
        "{printed:?}"
    );
    assert!(
        printed
            .iter()
            .any(|line| line.split_whitespace().collect::<Vec<_>>() == ["R15", "Face", "1"]),
        "{printed:?}"
    );
    assert!(printed.iter().any(|line| line == &"true"), "{printed:?}");
}

#[test]
fn applying_a_description_updates_the_live_character() {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = engine::avatar::native_r15_rig(&dom, "Char").unwrap();
    model.set_parent(Some(&workspace)).unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.boot();
    let dom = engine.context().dom();
    let model = dom
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap()
        .find_first_child("Char", false)
        .unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let mut fields = DescriptionFields::default();
    fields.colors[1] = Color3::new(1.0, 0.0, 0.0);
    fields.scales[2] = 1.0;
    {
        use rbx_script::CharacterService;
        let characters = engine.characters();
        let mut characters = characters.borrow_mut();
        characters
            .humanoid_apply_description(humanoid.referent(), &fields, false)
            .unwrap();
    }
    assert_eq!(
        part(&model, "UpperTorso").get_property("Color"),
        Some(Variant::Color3(Color3::new(1.0, 0.0, 0.0)))
    );
}

#[test]
fn parsing_the_avatar_documents_fills_every_description_field() {
    let v2 = serde_json::json!({
        "scales": {"height": 1.05, "width": 0.9, "head": 1.1, "depth": 0.95, "proportion": 0.2, "bodyType": 0.3},
        "playerAvatarType": "R15",
        "bodyColor3s": {
            "headColor3": "A3A2A5",
            "torsoColor3": "0D69AC",
            "rightArmColor3": "A3A2A5",
            "leftArmColor3": "F5CD30",
            "rightLegColor3": "6E99CA",
            "leftLegColor3": "1B2A35"
        },
        "assets": [
            {"id": 500, "name": "Face", "assetType": {"id": 18, "name": "Face"}},
            {"id": 501, "name": "Shirt", "assetType": {"id": 11, "name": "Shirt"}},
            {"id": 502, "name": "Cap", "assetType": {"id": 8, "name": "Hat"}},
            {"id": 503, "name": "Walk", "assetType": {"id": 55, "name": "WalkAnimation"}},
            {"id": 504, "name": "Body", "assetType": {"id": 27, "name": "Torso"}}
        ],
        "defaultShirtApplied": true,
        "defaultPantsApplied": false,
        "emotes": [{"name": "Hello", "assetId": 611, "position": 1}]
    });
    let v1 = serde_json::json!({
        "scales": {},
        "playerAvatarType": "R15",
        "bodyColors": {
            "headColorId": 194,
            "torsoColorId": 23,
            "rightArmColorId": 194,
            "leftArmColorId": 194,
            "rightLegColorId": 102,
            "leftLegColorId": 102
        }
    });
    let appearance =
        engine::avatar::parse_appearance(7, &v2, Some(&v1)).expect("a parsed appearance");
    assert_eq!(appearance.rig_type, 1);
    assert_eq!(appearance.scales, [0.3, 1.1, 1.05, 0.2, 0.95, 0.9]);
    assert_eq!(appearance.colors[1], Color3::from_rgb(13.0, 105.0, 172.0));
    assert_eq!(
        appearance.brick_colors[0],
        Some(BrickColor::from_number(194))
    );
    let fields = appearance.description();
    assert_eq!(fields.face, 500);
    assert_eq!(fields.clothing[0], 501);
    assert_eq!(fields.accessories[1], "502");
    assert_eq!(fields.animations[0], 503);
    assert_eq!(fields.body_parts[1], 504);
    assert!(fields.emotes.contains("Hello"));
    assert!(fields.equipped_emotes.contains("Hello"));
    let info = appearance.info();
    let rbx_script::AvatarInfoValue::Table(entries) = info else {
        panic!("the info dictionary is a table");
    };
    assert!(entries.iter().any(|(key, _)| key == "bodyColors"));
    assert!(entries.iter().any(|(key, _)| key == "bodyColor3s"));
}

#[test]
#[ignore = "needs network: fetches a known public user's avatar"]
fn live_avatar_fetch_for_a_known_public_user() {
    let mut host = AvatarHost::new(AvatarConfig::new(
        true,
        std::env::temp_dir().join("rustblox-avatar-live"),
    ));
    // 156 is a long-lived public account with a classic R6 avatar.
    let appearance = host.appearance(156).expect("the public avatar document");
    assert!(!appearance.assets.is_empty());
    let fields = appearance.description();
    assert!(
        fields
            .colors
            .iter()
            .any(|color| *color != Color3::new(0.0, 0.0, 0.0))
    );
    let info = appearance.info();
    let rbx_script::AvatarInfoValue::Table(entries) = info else {
        panic!("the info dictionary is a table");
    };
    assert!(entries.iter().any(|(key, _)| key == "assets"));
}

/// The default `Animate`/`Health` models installed for a spawned avatar.
///
/// The real models come from a client install; this fixture writes the same
/// model shape (a `LocalScript` named `Animate` and a `Script` named `Health`)
/// so the character-script install path is exercised without Roblox content.
#[test]
fn a_spawned_avatar_receives_the_default_character_scripts() {
    let root = std::env::temp_dir().join(format!("rbx-avatar-scripts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("Animate.rbxmx"),
        r#"<roblox xmlns="http://www.roblox.com/roblox.xsd" version="4">
            <Item class="LocalScript" referent="RBXA">
                <Properties>
                    <string name="Name">Animate</string>
                    <ProtectedString name="Source"><![CDATA[print("avatar-animate")]]></ProtectedString>
                </Properties>
            </Item>
        </roblox>"#,
    )
    .unwrap();
    std::fs::write(
        root.join("Health.rbxmx"),
        r#"<roblox xmlns="http://www.roblox.com/roblox.xsd" version="4">
            <Item class="Script" referent="RBXB">
                <Properties>
                    <string name="Name">Health</string>
                    <ProtectedString name="Source"><![CDATA[print("avatar-health")]]></ProtectedString>
                </Properties>
            </Item>
        </roblox>"#,
    )
    .unwrap();
    let scripts = engine::load_character_scripts(&root).expect("synthetic character scripts");

    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("AvatarUser".to_owned()));
    set(&player, "UserId", Variant::Int64(42));
    player.set_parent(Some(&players)).unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.set_character_scripts(Some(scripts));
    engine.set_avatar_host(avatar_host(42));
    engine.boot();
    engine.advance(1.0 / 60.0);

    let dom = engine.context().dom();
    let player = dom
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child("AvatarUser", false)
        .unwrap();
    let referent = match player.get_property("Character") {
        Some(Variant::Ref(Some(referent))) => referent,
        other => panic!("Character = {other:?}"),
    };
    let model = dom.instance(referent).unwrap();
    // The avatar rig is R15, so the R15 `Animate` model is chosen.
    let animate = model
        .find_first_child("Animate", false)
        .expect("the default Animate script");
    assert_eq!(animate.class_name(), "LocalScript");
    assert_eq!(
        animate.get_property("Source"),
        Some(Variant::ProtectedString(ProtectedString(
            "print(\"avatar-animate\")".to_owned()
        )))
    );
    let health = model
        .find_first_child("Health", false)
        .expect("the default Health script");
    assert_eq!(health.class_name(), "Script");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn head_scale_scales_the_head_mesh_not_just_the_part() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let model = engine::avatar::native_r15_rig(&dom, "Rig").unwrap();
    let head = part(&model, "Head");
    let mesh = head
        .children()
        .into_iter()
        .find(|child| child.class_name() == "SpecialMesh")
        .expect("the R15 head has a SpecialMesh");
    assert_eq!(get_vec(&mesh, "Scale"), vec(1.25, 1.25, 1.25));
    engine::avatar::rescale_rig(&dom, &model, &[0.0, 1.0, 1.0, 0.0, 1.0, 2.0]).unwrap();
    assert_eq!(get_vec(&mesh, "Scale"), vec(2.5, 2.5, 2.5));
    assert_eq!(get_vec(&head, "Size"), vec(4.0, 2.0, 2.0));
    engine::avatar::rescale_rig(&dom, &model, &[0.0, 1.0, 1.0, 0.0, 1.0, 1.0]).unwrap();
    assert_eq!(get_vec(&mesh, "Scale"), vec(1.25, 1.25, 1.25));
    assert_eq!(get_vec(&head, "Size"), vec(2.0, 1.0, 1.0));
}

#[test]
fn accessory_weld_aligns_the_handle_attachment_with_the_head_socket() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let model = engine::avatar::native_r6_rig(&dom, "Rig").unwrap();
    let head = part(&model, "Head");
    let socket = head
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Attachment" && child.name() == "HatAttachment")
        .expect("the head has a HatAttachment socket");
    let socket_world = get_cframe(&head) * get_cframe(&socket);

    let accessory = dom.create_for_load("Accessory").unwrap();
    set(
        &accessory,
        "Name",
        Variant::String("SyntheticHat".to_owned()),
    );
    accessory.set_parent(Some(&model)).unwrap();
    let handle = dom.create_for_load("Part").unwrap();
    set(&handle, "Name", Variant::String("Handle".to_owned()));
    set(&handle, "Size", Variant::Vector3(vec(1.0, 0.8, 1.0)));
    handle.set_parent(Some(&accessory)).unwrap();
    let attachment = dom.create_for_load("Attachment").unwrap();
    set(
        &attachment,
        "Name",
        Variant::String("HatAttachment".to_owned()),
    );
    set(
        &attachment,
        "CFrame",
        Variant::CFrame(CFrame::from_position(vec(0.0, -0.15, 0.15))),
    );
    attachment.set_parent(Some(&handle)).unwrap();

    engine::avatar::attach_accessory(&dom, &model, &accessory).unwrap();
    let handle_world = get_cframe(&handle);
    assert!(
        (handle_world.position() - vec(0.0, 2.25, -0.15)).magnitude() < EPS,
        "handle at {:?}",
        handle_world.position()
    );
    let aligned = handle_world * get_cframe(&attachment);
    assert!(
        (aligned.position() - socket_world.position()).magnitude() < EPS,
        "handle attachment at {:?}, socket at {:?}",
        aligned.position(),
        socket_world.position()
    );
    for axis in [vec(1.0, 0.0, 0.0), vec(0.0, 1.0, 0.0), vec(0.0, 0.0, 1.0)] {
        let a = aligned.rotation() * axis;
        let b = socket_world.rotation() * axis;
        assert!(
            (a - b).magnitude() < EPS,
            "rotated {axis:?} to {a:?} vs {b:?}"
        );
    }
}
