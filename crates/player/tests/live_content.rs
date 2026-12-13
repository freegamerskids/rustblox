//! Live content wiring: prime after the join, refresh on later changes, and
//! the render, GUI and audio hand-offs.
//!
//! Every test joins a loopback `ServerSession` through a synthetic ticket. The
//! content fixtures are synthetic PNG, glTF and WAV bytes in a temporary
//! directory; the remote path uses a scripted transport and opens no socket.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use player::client::overlay::{GuiFrame, GuiOverlay, StoreImageResolver};
use player::engine::auth::{PlaceJoin, PlaceTicket};
use player::engine::live::{LiveClient, PendingJoin};
use player::engine::{
    ContentConfig, ContentHost, MonospaceFontMetrics, PlaceClasses, RemoteConfig, SceneSettings,
    SharedContentHost,
};
use rbx_assets::{AssetFetchStatus, RemoteError, RemoteRequest, RemoteResponse, RemoteSource};
use rbx_dom::{Dom, Instance};
use rbx_math::{Vector2, Vector3};
use rbx_net::roblox::join::{JoinData, JoinSchema, NetValueLimits};
use rbx_net::roblox::{
    Globals, JoinRejection, ServerConfig, ServerSession, TicketRequest, TicketVerdict,
    UdpTransport, VerifiedIdentity, with_remote_events,
};
use rbx_raknet::Address;
use rbx_render::Geometry;
use rbx_render::gpu::OverlayCommand;
use rbx_variant::{Content, ContentId, EnumValue, ProtectedString, Variant};
use sha2::{Digest, Sha256};

const DT: f64 = 1.0 / 60.0;
const SERVER_PEER: u32 = 1;
const PLAYER_ID: i64 = 9;
const PLACE_ID: i64 = 123_456;
const DT_FOR_MESH: f32 = 1.0 / 60.0;

const CLASSES: &[&str] = &[
    "Workspace",
    "Players",
    "Player",
    "ReplicatedFirst",
    "LocalScript",
    "StarterGui",
    "ScreenGui",
    "ImageLabel",
    "Part",
    "MeshPart",
    "SpecialMesh",
    "SurfaceAppearance",
    "Decal",
    "Sound",
    "Animation",
];

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustblox-live-content-{label}-{}-{sequence}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temporary directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("temporary parent");
        }
        std::fs::write(path, bytes).expect("temporary file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn png(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let rgba: Vec<u8> = pixel
            .iter()
            .copied()
            .cycle()
            .take((width * height * 4) as usize)
            .collect();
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

/// A synthetic version 1.01 one-triangle FileMesh from the spec text form.
fn filemesh_triangle() -> Vec<u8> {
    let mut bytes = b"version 1.01\n1\n".to_vec();
    bytes.extend_from_slice(b"[0,0,0][0,0,1][0,0,0][1,0,0][0,0,1][1,0,0][0,1,0][0,0,1][0,1,0]");
    bytes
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
  </Item>
  <Item class="Keyframe" referent="RBX3">
    <Properties><string name="Name">End</string><float name="Time">1</float></Properties>
  </Item>
</Item>
</roblox>"#
        .to_vec()
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct Entry<'a> {
    id: &'a str,
    kind: &'a str,
    path: &'a str,
}

fn manifest(directory: &TempDir, entries: &[(Entry<'_>, Vec<u8>)]) {
    let mut text = String::from("{\"version\":1,\"entries\":[");
    for (index, (entry, bytes)) in entries.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&format!(
            "{{\"id\":\"{}\",\"kind\":\"{}\",\"path\":\"{}\",\"sha256\":\"{}\",\"size\":{}}}",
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

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .create_for_load(class)
        .unwrap_or_else(|error| panic!("create {class}: {error}"));
    set(&instance, "Name", Variant::String(name.to_owned()));
    instance
        .set_parent(Some(parent))
        .unwrap_or_else(|error| panic!("parent {name}: {error}"));
    instance
}

fn content_id(id: &str) -> Variant {
    Variant::ContentId(ContentId(id.to_owned()))
}

fn content_uri(id: &str) -> Variant {
    Variant::Content(Content::Uri(id.to_owned()))
}

/// The server-side place: a MeshPart with a SurfaceAppearance and a texture,
/// an ImageLabel, a Sound and an Animation, plus a ReplicatedFirst script that
/// reports the decoded sound.
fn server_place(texture: &str, with_surface: bool) -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();

    let workspace = root
        .get_service("Workspace")
        .expect("Workspace")
        .expect("Workspace is a service");
    let part = make(&dom, "MeshPart", &workspace, "MeshPart");
    set(
        &part,
        "Size",
        Variant::Vector3(Vector3::new(10.0, 8.0, 4.0)),
    );
    set(&part, "Anchored", Variant::Bool(true));
    set(&part, "MeshId", content_id("rbxassetid://10"));
    set(&part, "TextureID", content_id(texture));
    if with_surface {
        let surface = make(&dom, "SurfaceAppearance", &part, "Surface");
        set(&surface, "ColorMapContent", content_uri(texture));
        set(&surface, "NormalMapContent", content_uri("rbxassetid://11"));
        let decal = make(&dom, "Decal", &part, "Decal");
        set(&decal, "Texture", content_id("rbxassetid://12"));

        let holder = make(&dom, "Part", &workspace, "MeshHolder");
        let special = make(&dom, "SpecialMesh", &holder, "Mesh");
        set(&special, "MeshType", Variant::Enum(EnumValue(5)));
        set(&special, "MeshId", content_id("rbxassetid://13"));
    }

    let sound = make(&dom, "Sound", &workspace, "Sound");
    set(&sound, "SoundId", content_id("rbxassetid://300"));
    let animation = make(&dom, "Animation", &workspace, "Animation");
    set(&animation, "AnimationId", content_id("rbxassetid://400"));

    let starter_gui = root
        .get_service("StarterGui")
        .expect("StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Hud");
    let label = make(&dom, "ImageLabel", &screen, "Badge");
    set(
        &label,
        "Size",
        Variant::UDim2(rbx_math::UDim2::from_offset(32.0, 32.0)),
    );
    set(&label, "Image", content_id("rbxassetid://100"));

    let replicated_first = root
        .get_service("ReplicatedFirst")
        .expect("ReplicatedFirst")
        .expect("ReplicatedFirst is a service");
    let script = make(&dom, "LocalScript", &replicated_first, "Watch");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
local sound = workspace.Sound
sound.Loaded:Connect(function(id)
    print("sound", id, sound.IsLoaded, sound.TimeLength > 0)
end)
"#
            .to_owned(),
        )),
    );
    dom
}

/// A place whose only content is one ImageLabel image, for the remote path.
fn remote_place() -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Hud");
    let label = make(&dom, "ImageLabel", &screen, "Badge");
    set(
        &label,
        "Size",
        Variant::UDim2(rbx_math::UDim2::from_offset(32.0, 32.0)),
    );
    set(&label, "Image", content_id("rbxassetid://8888"));
    dom
}

fn schema() -> JoinSchema {
    let database = rbx_reflection::database();
    let schema = JoinSchema::from_reflection_with_specialized(
        database,
        CLASSES,
        rbx_net::roblox::SPECIALIZED_PROPERTY_NAMES,
    )
    .expect("build schema");
    with_remote_events(schema).expect("add remote events")
}

fn ticket(port: u16) -> PlaceTicket {
    let mut join = PlaceJoin::default();
    join.place_id = PLACE_ID;
    join.user_id = Some(PLAYER_ID);
    join.machine_address = Some("127.0.0.1".to_owned());
    join.server_port = Some(port);
    let join = join.with_session_id(b"live-content-test".to_vec());
    PlaceTicket::from_test_parts(b"TICKET".to_vec(), join, 0)
}

fn accepting_verifier() -> Box<dyn rbx_net::roblox::TicketVerifier> {
    Box::new(|request: &TicketRequest<'_>| {
        if request.ticket == b"TICKET" {
            TicketVerdict::Accepted(VerifiedIdentity {
                player_id: request.player_id,
            })
        } else {
            TicketVerdict::Rejected(JoinRejection::InvalidTicket)
        }
    })
}

struct LiveHarness {
    _server: ServerSession,
    client: LiveClient,
}

fn join_live(server_dom: Dom, content: SharedContentHost) -> LiveHarness {
    let schema = schema();
    let schema_bytes = schema
        .encode(&NetValueLimits::DEFAULT)
        .expect("encode schema");
    let roots = server_dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export server tree");
    let join_data = JoinData::from_tree(&tree, &schema, SERVER_PEER, &NetValueLimits::DEFAULT)
        .expect("build join data");

    let transport = UdpTransport::bind("127.0.0.1:0").expect("bind server socket");
    let address = transport.local_address().expect("server address");
    let port = match address {
        Address::V4 { port, .. } => port,
        other => panic!("unexpected server address {other:?}"),
    };
    let mut server = ServerSession::new(
        Box::new(transport),
        0x0123_4567_89AB_CDEF,
        ServerConfig {
            schema: schema_bytes,
            globals: Globals {
                peer_id: SERVER_PEER,
                ..Globals::default()
            },
            ..ServerConfig::default()
        },
        accepting_verifier(),
    );

    let ticket = ticket(port);
    let mut pending = PendingJoin::connect(&ticket).expect("open transport");
    let mut now = 100u64;
    for _ in 0..5_000 {
        let _ = server.poll(now).expect("server poll");
        let _ = pending.poll(now).expect("client poll");
        if server.joined().is_some() && pending.is_joined() {
            break;
        }
        now += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(server.joined().is_some(), "server did not join");
    assert!(pending.is_joined(), "client did not join");

    server
        .send_join_data(now, &join_data, &schema)
        .expect("send join data");
    server
        .send_chain(now, &[(0x10, &[0, 0, 0, 13])])
        .expect("send tag 13");

    for _ in 0..2_000 {
        let _ = server.poll(now).expect("server poll");
        let _ = pending.poll(now).expect("client poll");
        if pending.is_ready() {
            break;
        }
        now += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(pending.is_ready(), "client did not receive the join data");
    let client = pending
        .finish_with_content(content)
        .expect("build live client");
    LiveHarness {
        _server: server,
        client,
    }
}

fn local_content(directory: &TempDir) -> SharedContentHost {
    let place = directory.path().join("place.rbxlx");
    std::fs::write(&place, b"<roblox version=\"4\"></roblox>").expect("place");
    let config = ContentConfig::resolve(&place, Some(directory.path().join("content")))
        .expect("content config");
    Rc::new(RefCell::new(
        ContentHost::new(&config).expect("content host"),
    ))
}

fn settings() -> SceneSettings {
    SceneSettings {
        frame_index: 1,
        frame_delta: DT_FOR_MESH,
        viewport: rbx_render::Viewport::new(Vector2::new(800.0, 600.0)),
        ..SceneSettings::default()
    }
}

fn lines(client: &mut LiveClient) -> Vec<String> {
    client
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

#[test]
fn a_live_join_primes_textures_meshes_images_sounds_and_animation() {
    let directory = TempDir::new("prime");
    let image = png(2, 2, [255, 0, 0, 255]);
    let (gltf, buffer) = gltf();
    let audio = wav_pcm16(8000, &vec![0i16; 400]);
    let animation = animation_container();
    manifest(
        &directory,
        &[
            (
                Entry {
                    id: "rbxassetid://100",
                    kind: "image",
                    path: "badge.png",
                },
                image.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://10",
                    kind: "mesh",
                    path: "quad.gltf",
                },
                gltf.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://11",
                    kind: "image",
                    path: "normal.png",
                },
                image.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://12",
                    kind: "image",
                    path: "decal.png",
                },
                image.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://13",
                    kind: "mesh",
                    path: "triangle.mesh",
                },
                filemesh_triangle(),
            ),
            (
                Entry {
                    id: "rbxassetid://300",
                    kind: "audio",
                    path: "tone.wav",
                },
                audio.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://400",
                    kind: "animation",
                    path: "wave.rbxmx",
                },
                animation.clone(),
            ),
        ],
    );
    directory.write("content/badge.png", &image);
    directory.write("content/quad.gltf", &gltf);
    directory.write("content/normal.png", &image);
    directory.write("content/decal.png", &image);
    directory.write("content/triangle.mesh", &filemesh_triangle());
    directory.write("content/tone.wav", &audio);
    directory.write("content/wave.rbxmx", &animation);
    directory.write("content/mesh.bin", &buffer);

    let content = local_content(&directory);
    let LiveHarness {
        _server,
        mut client,
    } = join_live(server_place("rbxassetid://100", true), Rc::clone(&content));
    client.advance(DT);
    let mut output = lines(&mut client);
    for _ in 0..10 {
        if output.iter().any(|line| line.starts_with("sound ")) {
            break;
        }
        client.advance(DT);
        output.extend(lines(&mut client));
    }
    assert_eq!(
        output,
        vec!["sound rbxassetid://300 true true".to_owned()],
        "the Sound.Loaded record proves the audio host resolved the primed asset"
    );

    let input = client.engine_mut().build_frame_input(&settings());
    let part = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("MeshPart"))
        .expect("the replicated MeshPart reaches the scene");
    let Geometry::Mesh { mesh, size } = &part.geometry else {
        panic!("the primed mesh must replace the block fallback");
    };
    // `BasePart.Size` is a specialised property and is not in the join
    // snapshot, so the replica keeps the class default here.
    assert_eq!(*size, Vector3::new(4.0, 1.0, 2.0));
    assert!((mesh.bounds.min.x - -2.0).abs() < 1e-5);
    assert!((mesh.bounds.max.y - 0.5).abs() < 1e-5);
    let texture = part.texture.as_ref().expect("the primed TextureID loads");
    assert_eq!((texture.width, texture.height), (2, 2));
    let special = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("MeshHolder"))
        .expect("the FileMesh part reaches the scene");
    assert!(
        matches!(special.geometry, Geometry::Mesh { .. }),
        "the primed FileMesh must replace the block fallback"
    );

    let dom = client.engine().context().dom();
    let viewport = rbx_gui::Viewport::new(Vector2::new(200.0, 200.0), rbx_gui::Insets::default());
    let frame = GuiFrame::build(
        &dom,
        &MonospaceFontMetrics::default(),
        &viewport,
        Vector2::ZERO,
    )
    .expect("gui frame");
    let mut overlay =
        GuiOverlay::new(Box::new(StoreImageResolver::new(Rc::clone(&content)))).expect("overlay");
    let list = overlay.convert(frame.draw_list(), &frame.image_owners, 1.0);
    assert!(
        list.commands
            .iter()
            .any(|command| matches!(command, OverlayCommand::Image(_))),
        "the primed ImageLabel image must reach the overlay"
    );

    let mut host = content.borrow_mut();
    let provider = host.provider();
    for key in [
        "rbxassetid://10",
        "rbxassetid://11",
        "rbxassetid://12",
        "rbxassetid://13",
        "rbxassetid://100",
        "rbxassetid://300",
        "rbxassetid://400",
    ] {
        assert_eq!(
            provider.key_status(key),
            AssetFetchStatus::Success,
            "{key} must be primed"
        );
    }
}

#[test]
fn a_content_property_written_after_the_join_is_requested() {
    let directory = TempDir::new("change");
    let first = png(2, 2, [255, 0, 0, 255]);
    let second = png(3, 1, [0, 255, 0, 255]);
    let (gltf, buffer) = gltf();
    let audio = wav_pcm16(8000, &vec![0i16; 400]);
    let animation = animation_container();
    manifest(
        &directory,
        &[
            (
                Entry {
                    id: "rbxassetid://100",
                    kind: "image",
                    path: "first.png",
                },
                first.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://101",
                    kind: "image",
                    path: "second.png",
                },
                second.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://10",
                    kind: "mesh",
                    path: "quad.gltf",
                },
                gltf.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://300",
                    kind: "audio",
                    path: "tone.wav",
                },
                audio.clone(),
            ),
            (
                Entry {
                    id: "rbxassetid://400",
                    kind: "animation",
                    path: "wave.rbxmx",
                },
                animation.clone(),
            ),
        ],
    );
    directory.write("content/first.png", &first);
    directory.write("content/second.png", &second);
    directory.write("content/quad.gltf", &gltf);
    directory.write("content/mesh.bin", &buffer);
    directory.write("content/tone.wav", &audio);
    directory.write("content/wave.rbxmx", &animation);

    let content = local_content(&directory);
    let LiveHarness {
        _server,
        mut client,
    } = join_live(server_place("rbxassetid://100", false), Rc::clone(&content));
    client.advance(DT);

    let dom = client.engine().context().dom();
    let part = dom
        .root()
        .find_first_child_which_is_a("MeshPart", true)
        .expect("replica MeshPart");
    set(&part, "TextureID", content_id("rbxassetid://101"));
    assert_eq!(
        content
            .borrow_mut()
            .provider()
            .key_status("rbxassetid://101"),
        AssetFetchStatus::None,
        "the observer must not request inside the tree write"
    );
    // The headless frame driver uses this path even without a timing report.
    player::client::PlayHost::advance_profiled(&mut client, DT, None);
    let input = client.engine_mut().build_frame_input(&settings());
    let part = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("MeshPart"))
        .expect("the replicated MeshPart reaches the scene");
    let texture = part
        .texture
        .as_ref()
        .expect("the changed texture must be requested and loaded");
    assert_eq!((texture.width, texture.height), (3, 1));
}

#[derive(Debug)]
struct FakeState {
    responses: VecDeque<Result<RemoteResponse, RemoteError>>,
    requests: Vec<RemoteRequest>,
}

#[derive(Debug, Clone)]
struct FakeSource {
    state: Rc<RefCell<FakeState>>,
}

impl FakeSource {
    fn new(responses: Vec<Result<RemoteResponse, RemoteError>>) -> Self {
        Self {
            state: Rc::new(RefCell::new(FakeState {
                responses: responses.into(),
                requests: Vec::new(),
            })),
        }
    }

    fn request_count(&self) -> usize {
        self.state.borrow().requests.len()
    }
}

impl RemoteSource for FakeSource {
    fn fetch(&self, request: &RemoteRequest) -> Result<RemoteResponse, RemoteError> {
        let mut state = self.state.borrow_mut();
        state.requests.push(request.clone());
        state.responses.pop_front().unwrap_or_else(|| {
            panic!(
                "fake transport ran out of responses for asset {}",
                request.asset_id()
            )
        })
    }
}

#[test]
fn a_missing_local_image_is_fetched_by_a_fake_remote_transport() {
    let directory = TempDir::new("remote");
    let image = png(1, 1, [10, 20, 30, 255]);
    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(image, "image/png"))]);
    let probe = source.clone();
    let cache = directory.path().join("cache");
    let config = ContentConfig::empty(directory.path()).with_remote(RemoteConfig::new(true, cache));
    let content: SharedContentHost = Rc::new(RefCell::new(
        ContentHost::with_remote_source(&config, Box::new(source)).expect("content host"),
    ));
    let LiveHarness {
        _server,
        mut client,
    } = join_live(remote_place(), Rc::clone(&content));
    client.advance(DT);
    assert_eq!(probe.request_count(), 1, "only the ImageLabel key fetches");

    let dom = client.engine().context().dom();
    let viewport = rbx_gui::Viewport::new(Vector2::new(200.0, 200.0), rbx_gui::Insets::default());
    let frame = GuiFrame::build(
        &dom,
        &MonospaceFontMetrics::default(),
        &viewport,
        Vector2::ZERO,
    )
    .expect("gui frame");
    let mut overlay =
        GuiOverlay::new(Box::new(StoreImageResolver::new(Rc::clone(&content)))).expect("overlay");
    let list = overlay.convert(frame.draw_list(), &frame.image_owners, 1.0);
    assert!(
        list.commands
            .iter()
            .any(|command| matches!(command, OverlayCommand::Image(_))),
        "the fetched ImageLabel image must reach the overlay"
    );
    let image = content.borrow_mut().ensure_image_rgba("rbxassetid://8888");
    assert_eq!(
        image.map(|(width, height, _)| (width, height)),
        Some((1, 1))
    );
}
