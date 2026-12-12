//! End-to-end content-directory tests.
//!
//! Every fixture is synthetic: PNG and WAV bytes are generated in the test,
//! the glTF buffer is a hand-written triangle list, and the containers are
//! small XML documents. No test reads the network or a Roblox asset.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use player::client::overlay::{GuiFrame, GuiOverlay, StoreImageResolver};
use player::engine::{self, ContentConfig, ContentHost, Engine, SceneSettings, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector2, Vector3};
use rbx_render::gpu::OverlayCommand;
use rbx_render::{Geometry, Viewport};
use rbx_script::ScriptContextKind;
use rbx_variant::{ContentId, EnumValue, ProtectedString, Variant};
use sha2::{Digest, Sha256};

const DT: f64 = 1.0 / 64.0;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustblox-assets-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(path, bytes).expect("write fixture");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

struct Entry<'a> {
    id: &'a str,
    kind: &'a str,
    path: &'a str,
    name: Option<&'a str>,
}

fn manifest(directory: &TempDir, entries: &[(Entry<'_>, Vec<u8>)]) {
    let mut text = String::from("{\"version\":1,\"entries\":[");
    for (index, (entry, bytes)) in entries.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        let name = entry
            .name
            .map(|name| format!(",\"name\":\"{name}\""))
            .unwrap_or_default();
        text.push_str(&format!(
            "{{\"id\":\"{}\",\"kind\":\"{}\",\"path\":\"{}\",\"sha256\":\"{}\",\"size\":{}{name}}}",
            entry.id,
            entry.kind,
            entry.path,
            digest(bytes),
            bytes.len()
        ));
    }
    text.push_str("]}");
    directory.write("content/manifest.json", text.as_bytes());
}

fn png(width: u32, height: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let rgba: Vec<u8> = pixels.iter().flat_map(|pixel| *pixel).collect();
        writer.write_image_data(&rgba).expect("png data");
    }
    bytes
}

fn wav_pcm16(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&data);
    bytes
}

/// A quad with source vertices A, B, C, D from the normalisation vector,
/// stored as two triangles plus a separate index buffer.
fn gltf() -> (Vec<u8>, Vec<u8>) {
    let positions: [f32; 12] = [
        0.0, 0.0, 0.0, // A
        2.0, 0.0, 0.0, // B
        0.0, 4.0, 0.0, // C
        0.0, 0.0, 6.0, // D
    ];
    let indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
    let mut buffer = Vec::new();
    for value in positions {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    for value in indices {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[2,4,6]},{"bufferView":1,"componentType":5125,"count":6,"type":"SCALAR"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":48},{"buffer":0,"byteOffset":48,"byteLength":24}],"buffers":[{"uri":"mesh.bin","byteLength":72}]}"#
        .as_bytes()
        .to_vec();
    (json, buffer)
}

/// A closed tetrahedron glTF, used for the collision-hull path.
fn gltf_tetrahedron() -> (Vec<u8>, Vec<u8>) {
    let positions: [f32; 12] = [
        0.0, 0.0, 0.0, // A
        2.0, 0.0, 0.0, // B
        0.0, 4.0, 0.0, // C
        0.0, 0.0, 6.0, // D
    ];
    let indices: [u32; 12] = [0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3];
    let mut buffer = Vec::new();
    for value in positions {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    for value in indices {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[2,4,6]},{"bufferView":1,"componentType":5125,"count":12,"type":"SCALAR"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":48},{"buffer":0,"byteOffset":48,"byteLength":48}],"buffers":[{"uri":"tetra.bin","byteLength":96}]}"#
        .as_bytes()
        .to_vec();
    (json, buffer)
}

fn animation_container() -> Vec<u8> {
    br#"<roblox version="4">
<Item class="KeyframeSequence" referent="RBX1">
  <Properties>
    <string name="Name">Wave</string>
    <bool name="Loop">true</bool>
    <token name="Priority">2</token>
  </Properties>
  <Item class="Keyframe" referent="RBX2">
    <Properties><string name="Name">Start</string><float name="Time">0</float></Properties>
    <Item class="Pose" referent="RBX3">
      <Properties>
        <string name="Name">RightArm</string>
        <CoordinateFrame name="CFrame">
          <X>0</X><Y>0</Y><Z>0</Z>
          <R00>1</R00><R01>0</R01><R02>0</R02>
          <R10>0</R10><R11>1</R11><R12>0</R12>
          <R20>0</R20><R21>0</R21><R22>1</R22>
        </CoordinateFrame>
      </Properties>
    </Item>
  </Item>
  <Item class="Keyframe" referent="RBX4">
    <Properties><string name="Name">End</string><float name="Time">1</float></Properties>
  </Item>
</Item>
</roblox>"#
        .to_vec()
}

fn model_container() -> Vec<u8> {
    br#"<roblox version="4">
<Item class="Model" referent="RBX1">
  <Properties><string name="Name">Doge</string></Properties>
  <Item class="Part" referent="RBX2">
    <Properties><string name="Name">Body</string></Properties>
  </Item>
</Item>
</roblox>"#
        .to_vec()
}

fn set(instance: &Instance, property: &str, value: Variant) {
    if instance.set_property(property, value.clone()).is_err() {
        instance
            .load_property(property, value)
            .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
    }
}

fn place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let workspace = root
        .get_service("Workspace")
        .expect("workspace")
        .expect("workspace service");
    let camera = dom
        .new_instance_with_parent("Camera", Some(&workspace))
        .expect("camera");
    camera
        .set_property(
            "CFrame",
            Variant::CFrame(CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO)),
        )
        .expect("camera cframe");
    workspace
        .set_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("current camera");
    dom
}

fn engine_with_unbooted(dom: Dom, directory: &TempDir) -> Engine {
    let place_path = directory.path().join("place.rbxlx");
    std::fs::write(&place_path, b"<roblox version=\"4\"></roblox>").expect("place");
    let config = ContentConfig::resolve(&place_path, Some(directory.path().join("content")))
        .expect("content config");
    let content = Rc::new(std::cell::RefCell::new(
        ContentHost::new(&config).expect("content host"),
    ));
    Engine::with_content(dom, ScriptContextKind::Server, content).expect("engine")
}

fn engine_with(dom: Dom, directory: &TempDir) -> Engine {
    let mut engine = engine_with_unbooted(dom, directory);
    engine.boot();
    engine
}

fn settings() -> SceneSettings {
    SceneSettings {
        frame_index: 1,
        frame_delta: DT as f32,
        viewport: Viewport::new(Vector2::new(800.0, 600.0)),
        ..SceneSettings::default()
    }
}

fn script(dom: &Dom, source: &str) -> Instance {
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("service")
        .expect("ServerScriptService");
    let script = dom
        .new_instance_with_parent("Script", Some(&service))
        .expect("script");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("source");
    script
}

fn local_script(dom: &Dom, source: &str) {
    let root = dom.root();
    let starter_player = root
        .get_service("StarterPlayer")
        .expect("service")
        .expect("StarterPlayer");
    let scripts = dom
        .new_instance_with_parent("StarterPlayerScripts", Some(&starter_player))
        .expect("StarterPlayerScripts");
    let script = dom
        .new_instance_with_parent("LocalScript", Some(&scripts))
        .expect("LocalScript");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("source");
}

fn session_with(dom: Dom, directory: &TempDir) -> Session {
    let place_path = directory.path().join("place.rbxlx");
    std::fs::write(&place_path, b"<roblox version=\"4\"></roblox>").expect("place");
    let config = ContentConfig::resolve(&place_path, Some(directory.path().join("content")))
        .expect("content config");
    let content = Rc::new(std::cell::RefCell::new(
        ContentHost::new(&config).expect("content host"),
    ));
    Session::with_content(dom, 1, DT, Some(content)).expect("session")
}

fn lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

#[test]
fn mesh_part_snapshot_has_the_normalised_vertex_bounds() {
    let directory = TempDir::new("mesh");
    let (gltf, buffer) = gltf();
    directory.write("content/mesh.bin", &buffer);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://10",
                kind: "mesh",
                path: "mesh.gltf",
                name: None,
            },
            gltf.clone(),
        )],
    );
    directory.write("content/mesh.gltf", &gltf);
    let dom = place();
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("workspace");
    let part = dom
        .new_instance_with_parent("MeshPart", Some(&workspace))
        .expect("mesh part");
    set(
        &part,
        "Size",
        Variant::Vector3(Vector3::new(10.0, 8.0, 4.0)),
    );
    set(
        &part,
        "MeshId",
        Variant::ContentId(ContentId("rbxassetid://10".to_owned())),
    );
    let mut engine = engine_with(dom, &directory);
    engine.advance(DT);
    let snapshot = engine.build_snapshot(&settings()).expect("snapshot");
    let item = snapshot
        .draw_items()
        .next()
        .expect("the mesh part is drawn");
    let Geometry::Mesh { mesh, .. } = &item.geometry else {
        panic!("expected imported mesh geometry, got {:?}", item.geometry);
    };
    assert!((mesh.bounds.min.x - -5.0).abs() < 1e-5);
    assert!((mesh.bounds.min.y - -4.0).abs() < 1e-5);
    assert!((mesh.bounds.min.z - -2.0).abs() < 1e-5);
    assert!((mesh.bounds.max.x - 5.0).abs() < 1e-5);
    assert!((mesh.bounds.max.y - 4.0).abs() < 1e-5);
    assert!((mesh.bounds.max.z - 2.0).abs() < 1e-5);
    assert!(engine.take_errors().is_empty());
}

#[test]
fn a_mesh_part_hull_reaches_the_physics_world() {
    let directory = TempDir::new("mesh-hull");
    let (gltf, buffer) = gltf_tetrahedron();
    directory.write("content/tetra.bin", &buffer);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://20",
                kind: "mesh",
                path: "tetra.gltf",
                name: None,
            },
            gltf.clone(),
        )],
    );
    directory.write("content/tetra.gltf", &gltf);
    let dom = place();
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("workspace");
    let part = dom
        .new_instance_with_parent("MeshPart", Some(&workspace))
        .expect("mesh part");
    set(
        &part,
        "Size",
        Variant::Vector3(Vector3::new(10.0, 8.0, 4.0)),
    );
    set(
        &part,
        "MeshId",
        Variant::ContentId(ContentId("rbxassetid://20".to_owned())),
    );
    set(&part, "Anchored", Variant::Bool(true));
    set(
        &part,
        "CollisionFidelity",
        Variant::Enum(EnumValue(1)), // Hull
    );
    let mut engine = engine_with(dom, &directory);
    let mut mirrored = None;
    for _ in 0..8 {
        engine.advance(DT);
        let physics = engine.physics();
        let provider = physics.borrow();
        if let Some(id) = provider.part_id(part.referent())
            && let Some(world_part) = provider.world().part(id)
        {
            mirrored = Some((world_part.volume(), world_part.mass()));
            if world_part.volume() < 100.0 {
                break;
            }
        }
    }
    let (volume, mass) = mirrored.expect("the mesh part is mirrored");
    let unit_volume = 2.0 * 4.0 * 6.0 / 6.0;
    let expected = unit_volume / (2.0 * 4.0 * 6.0) * (10.0 * 8.0 * 4.0);
    assert!(
        (volume - expected).abs() <= 0.05,
        "hull volume {volume}, expected {expected}"
    );
    assert!((mass / volume - 0.7).abs() <= 1e-3, "mass {mass}");
    assert!(engine.take_errors().is_empty());
}

#[test]
fn a_missing_mesh_draws_the_block_fallback() {
    let directory = TempDir::new("mesh-missing");
    manifest(&directory, &[]);
    let dom = place();
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("workspace");
    let part = dom
        .new_instance_with_parent("MeshPart", Some(&workspace))
        .expect("mesh part");
    set(&part, "Size", Variant::Vector3(Vector3::new(4.0, 2.0, 1.0)));
    set(
        &part,
        "MeshId",
        Variant::ContentId(ContentId("rbxassetid://404".to_owned())),
    );
    let mut engine = engine_with(dom, &directory);
    engine.advance(DT);
    let snapshot = engine.build_snapshot(&settings()).expect("snapshot");
    let item = snapshot.draw_items().next().expect("fallback block");
    match &item.geometry {
        Geometry::Primitive { size, .. } => {
            assert_eq!(*size, Vector3::new(4.0, 2.0, 1.0));
        }
        other => panic!("missing mesh must be a primitive block, got {other:?}"),
    }
}

#[test]
fn an_image_label_resolves_to_an_overlay_handle() {
    let directory = TempDir::new("image");
    let image = png(2, 2, &[[255, 0, 0, 255]; 4]);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://100",
                kind: "image",
                path: "pixel.png",
                name: None,
            },
            image.clone(),
        )],
    );
    directory.write("content/pixel.png", &image);
    let dom = place();
    let root = dom.root();
    let starter = root
        .get_service("StarterGui")
        .expect("starter")
        .expect("StarterGui");
    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&starter))
        .expect("screen");
    let label = dom
        .new_instance_with_parent("ImageLabel", Some(&screen))
        .expect("label");
    set(
        &label,
        "Size",
        Variant::UDim2(rbx_math::UDim2::from_offset(32.0, 32.0)),
    );
    set(
        &label,
        "Image",
        Variant::ContentId(ContentId("rbxassetid://100".to_owned())),
    );
    let mut engine = engine_with(dom, &directory);
    engine.advance(DT);
    let content = engine.content().expect("content").clone();
    let dom = engine.context().dom();
    let viewport = rbx_gui::Viewport::new(Vector2::new(200.0, 200.0), rbx_gui::Insets::default());
    let frame = GuiFrame::build(
        &dom,
        &player::engine::MonospaceFontMetrics::default(),
        &viewport,
        Vector2::ZERO,
    )
    .expect("gui frame");
    let mut overlay = GuiOverlay::new(Box::new(StoreImageResolver::new(content))).expect("overlay");
    let list = overlay.convert(frame.draw_list(), &frame.image_owners, 1.0);
    assert!(
        list.commands
            .iter()
            .any(|command| matches!(command, OverlayCommand::Image(_))),
        "the loaded image must produce an overlay image command"
    );
}

#[test]
fn sound_loaded_and_ended_use_the_decoded_length() {
    let directory = TempDir::new("sound");
    let frames = 2000u32;
    let audio = wav_pcm16(8000, &vec![0i16; frames as usize]);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://300",
                kind: "audio",
                path: "tone.wav",
                name: None,
            },
            audio.clone(),
        )],
    );
    directory.write("content/tone.wav", &audio);
    let dom = place();
    script(
        &dom,
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://300"
sound.Parent = workspace
sound.Loaded:Connect(function(id)
    print("loaded", id, sound.TimeLength)
end)
sound.Ended:Connect(function(id)
    print("ended", id)
end)
sound:Play()
"#,
    );
    let mut engine = engine_with(dom, &directory);
    let mut loaded_frame = None;
    let mut ended_frame = None;
    for frame in 0..40 {
        engine.advance(DT);
        for line in lines(&mut engine) {
            if line.starts_with("loaded ") {
                assert!(line.contains("0.25"), "TimeLength must be 0.25: {line}");
                loaded_frame = Some(frame);
            }
            if line.starts_with("ended ") {
                ended_frame = Some(frame);
            }
        }
    }
    let loaded = loaded_frame.expect("Loaded must fire");
    let ended = ended_frame.expect("Ended must fire");
    // The load frame runs the first mixer step, so the remaining fifteen
    // steps cover the 0.25 s buffer exactly.
    assert_eq!(ended - loaded, 15, "0.25 s at 1/64 s is sixteen steps");
    assert!(engine.take_errors().is_empty());
}

#[test]
fn preload_callbacks_run_in_collection_order() {
    let directory = TempDir::new("preload");
    let image = png(2, 2, &[[0, 255, 0, 255]; 4]);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://200",
                kind: "image",
                path: "ok.png",
                name: None,
            },
            image.clone(),
        )],
    );
    directory.write("content/ok.png", &image);
    let dom = place();
    script(
        &dom,
        r#"
local provider = game:GetService("ContentProvider")
local cached = Instance.new("ImageLabel")
cached.Image = "rbxassetid://200"
local missing = Instance.new("ImageLabel")
missing.Image = "rbxassetid://201"
provider:PreloadAsync({cached, missing}, function(id, status)
    print("callback", id, status.Name)
end)
print("done")
"#,
    );
    let mut engine = engine_with(dom, &directory);
    engine.advance(DT);
    let lines: Vec<String> = lines(&mut engine)
        .into_iter()
        .filter(|line| line.starts_with("callback ") || line == "done")
        .collect();
    assert_eq!(
        lines,
        [
            "callback rbxassetid://200 Success",
            "callback rbxassetid://201 Failure",
            "done"
        ]
    );
    assert!(engine.take_errors().is_empty());
}

#[test]
fn insert_service_loads_a_local_model_and_reports_missing_ids() {
    let directory = TempDir::new("insert");
    let model = model_container();
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://500",
                kind: "model",
                path: "doge.rbxmx",
                name: None,
            },
            model.clone(),
        )],
    );
    directory.write("content/doge.rbxmx", &model);
    let dom = place();
    script(
        &dom,
        r#"
local insert = game:GetService("InsertService")
local provider = game:GetService("ContentProvider")
local failures = 0
provider.AssetFetchFailed:Connect(function(id)
    failures = failures + 1
    print("failed", id)
end)
local model = insert:LoadAsset(500)
print("model", model.ClassName, model.Name, #model:GetChildren())
local ok = pcall(function() return insert:LoadAsset(404) end)
print("missing", ok, failures)
"#,
    );
    let mut engine = engine_with(dom, &directory);
    for _ in 0..3 {
        engine.advance(DT);
    }
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "model Model Doge 1");
    assert_eq!(lines[1], "failed rbxassetid://404");
    assert_eq!(lines[2], "missing false 1");
    assert!(engine.take_errors().is_empty());
}

#[test]
fn load_animation_resolves_an_animation_container() {
    let directory = TempDir::new("animation");
    let animation = animation_container();
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://700",
                kind: "animation",
                path: "wave.rbxmx",
                name: None,
            },
            animation.clone(),
        )],
    );
    directory.write("content/wave.rbxmx", &animation);
    let dom = place();
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("workspace");
    let model = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("model");
    dom.new_instance_with_parent("Animator", Some(&model))
        .expect("animator");
    let animation_instance = dom
        .new_instance_with_parent("Animation", Some(&workspace))
        .expect("animation");
    set(
        &animation_instance,
        "AnimationId",
        Variant::ContentId(ContentId("rbxassetid://700".to_owned())),
    );
    script(
        &dom,
        r#"
local animator = workspace.Model.Animator
local track = animator:LoadAnimation(workspace.Animation)
print("track", track.Length, track.Looped, track.Priority.Name)
"#,
    );
    let mut engine = engine_with(dom, &directory);
    engine.advance(DT);
    let lines = lines(&mut engine);
    assert_eq!(lines, ["track 1 true Action"]);
    assert!(engine.take_errors().is_empty());
}

#[test]
fn image_status_signal_and_loaded_properties_follow_the_content_phase() {
    let directory = TempDir::new("status");
    let image = png(2, 2, &[[0, 0, 255, 255]; 4]);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://100",
                kind: "image",
                path: "blue.png",
                name: None,
            },
            image.clone(),
        )],
    );
    directory.write("content/blue.png", &image);
    let dom = place();
    let root = dom.root();
    let starter = root
        .get_service("StarterGui")
        .expect("starter")
        .expect("StarterGui");
    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&starter))
        .expect("screen");
    let label = dom
        .new_instance_with_parent("ImageLabel", Some(&screen))
        .expect("label");
    set(
        &label,
        "Size",
        Variant::UDim2(rbx_math::UDim2::from_offset(32.0, 32.0)),
    );
    let script = script(
        &dom,
        r#"
local provider = game:GetService("ContentProvider")
local label = game.StarterGui.ScreenGui.ImageLabel
local signal = provider:GetAssetFetchStatusChangedSignal("rbxassetid://100")
signal:Connect(function(status)
    print("status", status.Name)
end)
print("before", label.IsLoaded, label.ContentImageSize.X, label.ContentImageSize.Y, provider.RequestQueueSize)
label.Image = "rbxassetid://100"
print("loading", label.IsLoaded, label.ContentImageSize.X, label.ContentImageSize.Y, provider.RequestQueueSize)
"#,
    );
    let mut engine = engine_with_unbooted(dom, &directory);
    // `ContentImageSize` is a RobloxScriptSecurity member; run the probe with
    // the core identity the core UI uses.
    engine.context_mut().mark_core_script(&script);
    engine.boot();
    let booted = lines(&mut engine);
    assert_eq!(booted, ["before false 0 0 0", "loading false 0 0 1",]);
    engine.advance(DT);
    let first = lines(&mut engine);
    assert_eq!(first, ["status Loading", "status Success"]);
    let dom = engine.context().dom();
    let label = dom
        .root()
        .find_first_child_which_is_a("ImageLabel", true)
        .expect("label");
    assert_eq!(
        label.get_property("ContentImageSize"),
        Some(Variant::Vector2(Vector2::new(2.0, 2.0)))
    );
    assert!(engine.take_errors().is_empty());
}

#[test]
fn a_missing_mesh_is_not_retried_by_the_renderer() {
    let directory = TempDir::new("mesh-no-retry");
    manifest(&directory, &[]);
    let dom = place();
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("workspace");
    let part = dom
        .new_instance_with_parent("MeshPart", Some(&workspace))
        .expect("mesh part");
    set(&part, "Size", Variant::Vector3(Vector3::new(4.0, 2.0, 1.0)));
    set(
        &part,
        "MeshId",
        Variant::ContentId(ContentId("rbxassetid://404".to_owned())),
    );
    script(
        &dom,
        r#"
local provider = game:GetService("ContentProvider")
local failures = 0
provider.AssetFetchFailed:Connect(function(id)
    failures = failures + 1
end)
print("start")
"#,
    );
    let mut engine = engine_with(dom, &directory);
    for _ in 0..30 {
        engine.advance(DT);
        assert!(engine.build_snapshot(&settings()).is_some());
    }
    let content = engine.content().expect("content").clone();
    let failures = {
        let mut content = content.borrow_mut();
        let provider = content.provider();
        provider
            .failure("rbxassetid://404")
            .map(ToString::to_string)
    };
    assert!(
        failures.is_some(),
        "the missing mesh keeps a Failure record"
    );
    let mut content = content.borrow_mut();
    assert_eq!(content.provider().request_queue_size(), 0);
    assert!(
        !content
            .warnings()
            .iter()
            .any(|warning| warning.contains("404"))
    );
    assert!(engine.take_errors().is_empty());
}

#[test]
fn a_session_client_observes_every_status_transition_of_a_shared_asset() {
    let directory = TempDir::new("session-status");
    let image = png(2, 2, &[[0, 255, 0, 255]; 4]);
    manifest(
        &directory,
        &[
            (
                Entry {
                    id: "rbxassetid://700",
                    kind: "image",
                    path: "shared.png",
                    name: None,
                },
                image.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://701",
                    kind: "image",
                    path: "client.png",
                    name: None,
                },
                image.clone(),
            ),
        ],
    );
    directory.write("content/shared.png", &image);
    directory.write("content/client.png", &image);
    let dom = place();
    script(
        &dom,
        r#"
local provider = game:GetService("ContentProvider")
provider:GetAssetFetchStatusChangedSignal("rbxassetid://700"):Connect(function(status)
    print("server status", status.Name)
end)
local label = Instance.new("ImageLabel")
label.Image = "rbxassetid://700"
provider:PreloadAsync({label})
"#,
    );
    local_script(
        &dom,
        r#"
print("client start")
local provider = game:GetService("ContentProvider")
provider:GetAssetFetchStatusChangedSignal("rbxassetid://701"):Connect(function(status)
    print("client status", status.Name)
end)
local label = Instance.new("ImageLabel")
label.Image = "rbxassetid://701"
provider:PreloadAsync({label})
"#,
    );
    let mut session = session_with(dom, &directory);
    let mut output = Vec::new();
    for _ in 0..5 {
        session.advance();
        output.extend(
            session
                .take_outputs()
                .into_iter()
                .map(|record| format!("[{}] {}", record.context, record.text)),
        );
    }
    let statuses = |tag: &str, label: &str| -> Vec<String> {
        output
            .iter()
            .filter(|line| line.starts_with(&format!("[{tag}] {label} status ")))
            .cloned()
            .collect()
    };
    assert_eq!(
        statuses("server", "server"),
        [
            "[server] server status Loading",
            "[server] server status Success"
        ],
        "the server observes both transitions: {output:?}"
    );
    assert_eq!(
        statuses("client1", "client"),
        [
            "[client1] client status Loading",
            "[client1] client status Success"
        ],
        "the client observes the transitions the server requested: {output:?}"
    );
    let errors = session.take_errors();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

#[test]
fn a_preloaded_unparented_sound_loads_and_fires_loaded() {
    let directory = TempDir::new("preload-unparented-sound");
    let audio = wav_pcm16(8000, &vec![0i16; 2000]);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://310",
                kind: "audio",
                path: "tone.wav",
                name: None,
            },
            audio.clone(),
        )],
    );
    directory.write("content/tone.wav", &audio);
    let dom = place();
    script(
        &dom,
        r#"
local provider = game:GetService("ContentProvider")
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://310"
sound.Loaded:Connect(function(id)
    print("loaded", id, sound.IsLoaded, sound.TimeLength)
end)
provider:PreloadAsync({sound}, function(id, status)
    print("callback", id, status.Name)
end)
print("after preload")
"#,
    );
    let mut engine = engine_with(dom, &directory);
    let mut output = Vec::new();
    for _ in 0..3 {
        engine.advance(DT);
        output.extend(lines(&mut engine));
    }
    assert_eq!(
        output,
        [
            "callback rbxassetid://310 Success",
            "after preload",
            "loaded rbxassetid://310 true 0.25"
        ],
        "PreloadAsync must load an unparented Sound without a tree position"
    );
    assert!(engine.take_errors().is_empty());
}

#[test]
fn a_preloaded_unparented_audio_player_becomes_ready() {
    let directory = TempDir::new("preload-unparented-player");
    let audio = wav_pcm16(8000, &vec![0i16; 2000]);
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://311",
                kind: "audio",
                path: "clip.wav",
                name: None,
            },
            audio.clone(),
        )],
    );
    directory.write("content/clip.wav", &audio);
    let dom = place();
    script(
        &dom,
        r#"
local provider = game:GetService("ContentProvider")
local player = Instance.new("AudioPlayer")
player.Asset = "rbxassetid://311"
provider:PreloadAsync({player}, function(id, status)
    print("callback", id, status.Name)
end)
task.wait()
print("ready", player.IsReady, player.TimeLength)
"#,
    );
    let mut engine = engine_with(dom, &directory);
    let mut output = Vec::new();
    for _ in 0..3 {
        engine.advance(DT);
        output.extend(lines(&mut engine));
    }
    assert_eq!(
        output,
        ["callback rbxassetid://311 Success", "ready true 0.25"]
    );
    assert!(engine.take_errors().is_empty());
}

/// Builds a one-block BC1 DDS whose every texel is `value`.
fn solid_dds(value: u8) -> Vec<u8> {
    let mut bytes = vec![0u8; 128];
    bytes[0..4].copy_from_slice(b"DDS ");
    bytes[4..8].copy_from_slice(&124u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&4u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
    bytes[76..80].copy_from_slice(&32u32.to_le_bytes());
    bytes[80..84].copy_from_slice(&0x4u32.to_le_bytes());
    bytes[84..88].copy_from_slice(b"DXT1");
    let grey = u16::from(value >> 3) << 11 | u16::from(value >> 2) << 5 | u16::from(value >> 3);
    bytes.extend_from_slice(&grey.to_le_bytes());
    bytes.extend_from_slice(&grey.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes
}

#[test]
fn official_material_maps_replace_the_generated_atlas_tile() {
    let directory = TempDir::new("materials");
    directory.write("textures/grass/diffuse.dds", &solid_dds(63));
    let place = directory.path().join("place.rbxlx");
    std::fs::write(&place, b"<roblox/>").expect("place");
    let config = ContentConfig::resolve(&place, Some(directory.path().to_path_buf()))
        .expect("content config");
    let mut host = ContentHost::new(&config).expect("content host");
    let textures = host.material_textures();
    let tile = rbx_render::MATERIAL_TILE_SIZE;
    let layer = rbx_render::Material::Grass.atlas_index();
    let origin = (
        (layer % rbx_render::MATERIAL_ATLAS_COLUMNS) * tile,
        (layer / rbx_render::MATERIAL_ATLAS_COLUMNS) * tile,
    );
    let index = ((origin.1 * textures.diffuse().width + origin.0) * 4) as usize;
    let pixel = textures.diffuse().rgba[index];
    // The 5-bit red field of 63 expands to 57 on decode.
    assert_eq!(pixel, 57, "the official grass map did not replace the tile");
    // A material without an official file keeps its generated pattern.
    let brick = rbx_render::Material::Brick.atlas_index();
    let brick_origin = (
        (brick % rbx_render::MATERIAL_ATLAS_COLUMNS) * tile,
        (brick / rbx_render::MATERIAL_ATLAS_COLUMNS) * tile,
    );
    let brick_index = ((brick_origin.1 * textures.diffuse().width + brick_origin.0) * 4) as usize;
    assert_ne!(textures.diffuse().rgba[brick_index], 57);
}

#[test]
fn official_texture_pack_maps_replace_the_generated_atlas_tile() {
    let directory = TempDir::new("official-materials");
    directory.write(
        "content/files/grass.png",
        &png(2, 2, &[[200, 200, 200, 255]; 4]),
    );
    manifest(
        &directory,
        &[(
            Entry {
                id: "rbxassetid://135785243529195",
                kind: "image",
                path: "files/grass.png",
                name: None,
            },
            png(2, 2, &[[200, 200, 200, 255]; 4]),
        )],
    );
    let place = directory.path().join("place.rbxlx");
    std::fs::write(&place, b"<roblox/>").expect("place");
    let config = ContentConfig::resolve(&place, Some(directory.path().join("content")))
        .expect("content config");
    let mut host = ContentHost::new(&config).expect("content host");
    let textures = host.material_textures();
    let tile = rbx_render::MATERIAL_TILE_SIZE;
    let layer = rbx_render::Material::Grass.atlas_index();
    let origin = (
        (layer % rbx_render::MATERIAL_ATLAS_COLUMNS) * tile,
        (layer / rbx_render::MATERIAL_ATLAS_COLUMNS) * tile,
    );
    let index = ((origin.1 * textures.diffuse().width + origin.0) * 4) as usize;
    assert_eq!(
        textures.diffuse().rgba[index],
        200,
        "the official texture-pack map did not replace the generated tile"
    );
}
