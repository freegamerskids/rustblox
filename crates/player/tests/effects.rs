//! End-to-end tests for the effects wiring through `player::engine`.

use player::engine::{Engine, PlaceClasses, SceneSettings};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, NumberRange, NumberSequence, Vector2, Vector3};
use rbx_render::Viewport;
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, ProtectedString, Variant};

/// One 60 Hz scheduler frame.
const DT: f64 = 1.0 / 60.0;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn service(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service(name)
        .unwrap_or_else(|error| panic!("create {name}: {error}"))
        .unwrap_or_else(|| panic!("{name} is a service"))
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class}: {error}"));
    instance.set_name(name).expect("name is writable");
    instance
}

fn make_part(dom: &Dom, parent: &Instance, name: &str, cframe: CFrame, size: Vector3) -> Instance {
    let part = make(dom, "Part", parent, name);
    set(&part, "Size", Variant::Vector3(size));
    set(&part, "CFrame", Variant::CFrame(cframe));
    set(&part, "Anchored", Variant::Bool(true));
    part
}

fn make_camera(dom: &Dom, workspace: &Instance) {
    let camera = make(dom, "Camera", workspace, "Camera");
    set(
        &camera,
        "CFrame",
        Variant::CFrame(CFrame::look_at(Vector3::new(0.0, 0.0, 20.0), Vector3::ZERO)),
    );
    set(
        workspace,
        "CurrentCamera",
        Variant::Ref(Some(camera.referent())),
    );
}

fn client() -> (Dom, Engine) {
    let dom = Dom::new(PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    make_camera(&dom, &workspace);
    let engine = Engine::new(dom.clone(), ScriptContextKind::Client).expect("client engine");
    (dom, engine)
}

fn server() -> (Dom, Engine) {
    let dom = Dom::new(PlaceClasses::default());
    let engine = Engine::new(dom.clone(), ScriptContextKind::Server).expect("server engine");
    (dom, engine)
}

fn settings() -> SceneSettings {
    SceneSettings {
        frame_index: 1,
        frame_delta: DT as f32,
        viewport: Viewport::new(Vector2::new(128.0, 128.0)),
        ..SceneSettings::default()
    }
}

fn emitter(dom: &Dom, parent: &Instance, name: &str, rate: f32) -> Instance {
    let emitter = make(dom, "ParticleEmitter", parent, name);
    set(&emitter, "Rate", Variant::Float32(rate));
    set(
        &emitter,
        "Lifetime",
        Variant::NumberRange(NumberRange::try_new(10.0, 10.0).unwrap()),
    );
    set(
        &emitter,
        "Speed",
        Variant::NumberRange(NumberRange::try_new(0.0, 0.0).unwrap()),
    );
    set(&emitter, "SpreadAngle", Variant::Vector2(Vector2::ZERO));
    emitter
}

#[test]
fn natural_emission_rate_matches_the_spec() {
    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let part = make_part(
        &dom,
        &workspace,
        "EmitterPart",
        CFrame::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let emitter = emitter(&dom, &part, "ParticleEmitter", 12.0);
    let referent = emitter.referent();
    let mut counts = Vec::new();
    for frame in 1..=60 {
        engine.advance(DT);
        if matches!(frame, 4 | 5 | 10 | 20 | 60) {
            let count = engine
                .effects()
                .borrow()
                .particle_count(referent)
                .expect("the emitter is mirrored");
            counts.push((frame, count));
        }
    }
    assert_eq!(counts, vec![(4, 0), (5, 1), (10, 2), (20, 4), (60, 12)]);
}

#[test]
fn emit_and_clear_follow_the_script_semantics() {
    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&dom.root()))
        .expect("PlayerScripts is parentable");
    let part = make_part(
        &dom,
        &workspace,
        "EmitterPart",
        CFrame::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let emitter = emitter(&dom, &part, "ParticleEmitter", 0.0);
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            "local emitter = workspace.EmitterPart.ParticleEmitter\n\
             emitter:Emit(5)\n"
                .to_owned(),
        )),
    );
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let referent = emitter.referent();
    assert_eq!(engine.effects().borrow().particle_count(referent), Some(5));
    engine.effects().borrow_mut().clear(&emitter);
    assert_eq!(engine.effects().borrow().particle_count(referent), Some(0));
    engine.effects().borrow_mut().emit(&emitter, -3);
    assert_eq!(engine.effects().borrow().particle_count(referent), Some(0));
    engine.effects().borrow_mut().emit(&emitter, 2);
    assert_eq!(engine.effects().borrow().particle_count(referent), Some(2));
}

#[test]
fn explosion_hits_parts_in_workspace_order_and_applies_the_impulse() {
    let (dom, mut engine) = server();
    let workspace = service(&dom, "Workspace");
    let alpha = make_part(
        &dom,
        &workspace,
        "Alpha",
        CFrame::new(2.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let beta = make_part(
        &dom,
        &workspace,
        "Beta",
        CFrame::new(0.0, 2.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let far = make_part(
        &dom,
        &workspace,
        "Far",
        CFrame::new(8.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let script = make(&dom, "Script", &workspace, "Listener");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            "local explosion = workspace.Explosion\n\
             explosion.Hit:Connect(function(part, distance)\n\
                 print(part.Name, string.format(\"%.3f\", distance), string.format(\"%.3f\", part.AssemblyLinearVelocity.X))\n\
             end)\n"
                .to_owned(),
        )),
    );
    let explosion = make(&dom, "Explosion", &workspace, "Explosion");
    set(&explosion, "Position", Variant::Vector3(Vector3::ZERO));
    set(&explosion, "BlastRadius", Variant::Float32(4.0));
    set(&explosion, "BlastPressure", Variant::Float32(500_000.0));
    set(&explosion, "ExplosionType", Variant::Enum(EnumValue(0)));
    set(&workspace, "Gravity", Variant::Float32(0.0));
    set(&alpha, "Anchored", Variant::Bool(false));
    set(&beta, "Anchored", Variant::Bool(false));
    set(&far, "Anchored", Variant::Bool(false));

    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let physics_host = engine.physics();
    physics_host.borrow_mut().sync_tree();
    let mass = {
        let mut physics = physics_host.borrow_mut();
        let id = physics
            .part_id(alpha.referent())
            .expect("Alpha is mirrored");
        physics
            .world_mut()
            .assembly_mass(id)
            .expect("Alpha has mass")
    };
    engine.advance(DT);
    let lines: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    let expected = 500_000.0 / 6080.0 / mass;
    assert_eq!(
        lines,
        vec![
            format!("Alpha 1.500 {expected:.3}"),
            "Beta 1.500 0.000".to_owned()
        ]
    );
    let velocity = engine
        .physics()
        .borrow()
        .assembly_linear_velocity(alpha.referent())
        .expect("Alpha is simulated");
    assert!(
        (velocity.x - expected).abs() < 1e-2,
        "expected +X velocity {expected}, got {velocity:?}"
    );
    assert!(velocity.x > 0.0);
    let beta_velocity = engine
        .physics()
        .borrow()
        .assembly_linear_velocity(beta.referent())
        .expect("Beta is simulated");
    assert!(beta_velocity.y > 0.0);
    let far_velocity = engine
        .physics()
        .borrow()
        .assembly_linear_velocity(far.referent())
        .expect("Far is simulated");
    assert!(far_velocity.x.abs() < 1e-3);
}

#[test]
fn trail_records_cross_sections_as_the_part_moves() {
    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let part = make_part(
        &dom,
        &workspace,
        "TrailPart",
        CFrame::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let a0 = make(&dom, "Attachment", &part, "A0");
    set(&a0, "CFrame", Variant::CFrame(CFrame::new(-1.0, 0.0, 0.0)));
    let a1 = make(&dom, "Attachment", &part, "A1");
    set(&a1, "CFrame", Variant::CFrame(CFrame::new(1.0, 0.0, 0.0)));
    let trail = make(&dom, "Trail", &part, "Trail");
    set(&trail, "Attachment0", Variant::Ref(Some(a0.referent())));
    set(&trail, "Attachment1", Variant::Ref(Some(a1.referent())));
    set(&trail, "MinLength", Variant::Float32(0.1));
    set(&trail, "MaxLength", Variant::Float32(0.0));
    set(&trail, "Lifetime", Variant::Float32(5.0));
    set(
        &trail,
        "Transparency",
        Variant::NumberSequence(NumberSequence::constant(0.0)),
    );
    set(
        &trail,
        "WidthScale",
        Variant::NumberSequence(NumberSequence::constant(1.0)),
    );
    let referent = trail.referent();
    engine.advance(DT);
    assert_eq!(
        engine
            .effects()
            .borrow()
            .trail_cross_section_count(referent),
        Some(1)
    );
    for step in 1..=4 {
        set(
            &part,
            "CFrame",
            Variant::CFrame(CFrame::new(0.0, 0.0, step as f32)),
        );
        engine.advance(DT);
    }
    assert_eq!(
        engine
            .effects()
            .borrow()
            .trail_cross_section_count(referent),
        Some(5)
    );
    assert_eq!(
        engine.effects().borrow().trail_segment_count(referent),
        Some(4)
    );
}

#[test]
fn snapshot_contains_particle_beam_and_trail_draw_items() {
    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let part = make_part(
        &dom,
        &workspace,
        "EffectPart",
        CFrame::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let emitter = emitter(&dom, &part, "ParticleEmitter", 0.0);
    set(
        &emitter,
        "Color",
        Variant::ColorSequence(
            rbx_math::ColorSequence::constant(Color3::new(1.0, 0.4, 0.4)).unwrap(),
        ),
    );
    set(
        &emitter,
        "Size",
        Variant::NumberSequence(NumberSequence::constant(2.0)),
    );
    set(
        &emitter,
        "Lifetime",
        Variant::NumberRange(NumberRange::try_new(10.0, 10.0).unwrap()),
    );
    engine.effects().borrow_mut().emit(&emitter, 4);

    let a0 = make(&dom, "Attachment", &part, "Beam0");
    set(&a0, "CFrame", Variant::CFrame(CFrame::new(-2.0, 0.0, 0.0)));
    let a1 = make(&dom, "Attachment", &part, "Beam1");
    set(&a1, "CFrame", Variant::CFrame(CFrame::new(2.0, 0.0, 0.0)));
    let beam = make(&dom, "Beam", &part, "Beam");
    set(&beam, "Attachment0", Variant::Ref(Some(a0.referent())));
    set(&beam, "Attachment1", Variant::Ref(Some(a1.referent())));
    set(&beam, "Segments", Variant::Int32(4));
    set(&beam, "Width0", Variant::Float32(1.0));
    set(&beam, "Width1", Variant::Float32(1.0));
    set(&beam, "FaceCamera", Variant::Bool(true));

    let trail = make(&dom, "Trail", &part, "Trail");
    let t0 = make(&dom, "Attachment", &part, "Trail0");
    set(&t0, "CFrame", Variant::CFrame(CFrame::new(0.0, -1.0, 0.0)));
    let t1 = make(&dom, "Attachment", &part, "Trail1");
    set(&t1, "CFrame", Variant::CFrame(CFrame::new(0.0, 1.0, 0.0)));
    set(&trail, "Attachment0", Variant::Ref(Some(t0.referent())));
    set(&trail, "Attachment1", Variant::Ref(Some(t1.referent())));
    set(&trail, "MinLength", Variant::Float32(0.01));
    set(&trail, "Lifetime", Variant::Float32(5.0));

    engine.advance(DT);
    set(&part, "CFrame", Variant::CFrame(CFrame::new(0.0, 0.0, 2.0)));
    engine.advance(DT);
    let snapshot = engine
        .build_snapshot(&settings())
        .expect("the camera produces a snapshot");
    assert!(
        snapshot.effect_draw_item_count() >= 3,
        "expected particle, beam and trail items, got {}",
        snapshot.effect_draw_item_count()
    );
    let particles = snapshot
        .effects
        .iter()
        .find(|draw| draw.vertices.len() == 16)
        .expect("four particle quads");
    assert!(particles.texture.is_some(), "the sparkle default resolves");
    let beam = snapshot
        .effects
        .iter()
        .find(|draw| draw.path.ends_with(".Beam"))
        .expect("beam draw item");
    assert_eq!(beam.triangle_count(), 8, "four beam segments");
    let trail = snapshot
        .effects
        .iter()
        .find(|draw| draw.path.ends_with(".Trail"))
        .expect("trail draw item");
    assert_eq!(trail.triangle_count(), 2, "one trail segment");
}

#[test]
fn all_particle_orientation_modes_produce_billboards() {
    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let part = make_part(
        &dom,
        &workspace,
        "EmitterPart",
        CFrame::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    for (mode, name) in ["FacingCamera", "WorldUp", "Parallel", "Perpendicular"]
        .into_iter()
        .enumerate()
    {
        let attachment = make(&dom, "Attachment", &part, name);
        set(
            &attachment,
            "CFrame",
            Variant::CFrame(CFrame::new(mode as f32 * 3.0, 0.0, 0.0)),
        );
        let emitter = emitter(&dom, &attachment, "ParticleEmitter", 0.0);
        set(
            &emitter,
            "Orientation",
            Variant::Enum(EnumValue(mode as u32)),
        );
        set(
            &emitter,
            "Speed",
            Variant::NumberRange(NumberRange::try_new(5.0, 5.0).unwrap()),
        );
        engine.effects().borrow_mut().emit(&emitter, 1);
    }
    engine.advance(DT);
    let snapshot = engine
        .build_snapshot(&settings())
        .expect("the camera produces a snapshot");
    let quads: Vec<_> = snapshot
        .effects
        .iter()
        .filter(|draw| draw.vertices.len() == 4 && draw.triangle_count() == 2)
        .collect();
    assert_eq!(quads.len(), 4);
    for draw in &quads {
        assert!(
            draw.vertices
                .iter()
                .all(|vertex| { vertex.position.magnitude().is_finite() && vertex.color[3] > 0.0 })
        );
    }
    assert!(
        snapshot.effect_vertex_count() >= 16,
        "four billboards have sixteen vertices"
    );
}

/// The GPU pass is exercised only when an adapter is available.
#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_renders_particle_billboards() {
    use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};

    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let part = make_part(
        &dom,
        &workspace,
        "EmitterPart",
        CFrame::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    let emitter = emitter(&dom, &part, "ParticleEmitter", 0.0);
    set(
        &emitter,
        "Color",
        Variant::ColorSequence(
            rbx_math::ColorSequence::constant(Color3::new(1.0, 0.05, 0.05)).unwrap(),
        ),
    );
    set(
        &emitter,
        "Size",
        Variant::NumberSequence(NumberSequence::constant(6.0)),
    );
    set(&emitter, "LightEmission", Variant::Float32(1.0));
    engine.effects().borrow_mut().emit(&emitter, 1);
    engine.advance(DT);
    let snapshot = engine
        .build_snapshot(&settings())
        .expect("the camera produces a snapshot");
    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the ignored particle test");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let pixels = renderer
        .render_to_rgba(&snapshot, 64, 64)
        .expect("offscreen render succeeds");
    assert_eq!(pixels.len(), 64 * 64 * 4);
    let center = raw_pixel(&pixels, 64, 32, 32);
    let corner = raw_pixel(&pixels, 64, 2, 2);
    assert!(
        center[0] > corner[0] + 16,
        "the additive particle brightens red: center {center:?} corner {corner:?}"
    );
}

fn raw_pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let index = ((y * width + x) * 4) as usize;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

#[test]
fn client_explosion_fires_hit_and_queues_the_visual_burst() {
    let (dom, mut engine) = client();
    let workspace = service(&dom, "Workspace");
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&dom.root()))
        .expect("PlayerScripts is parentable");
    let part = make_part(
        &dom,
        &workspace,
        "Target",
        CFrame::new(2.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 1.0),
    );
    set(&workspace, "Gravity", Variant::Float32(0.0));
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            "local explosion = workspace.Explosion\n\
             explosion.Hit:Connect(function(part, distance)\n\
                 print(\"ClientHit\", string.format(\"%.3f\", distance))\n\
             end)\n"
                .to_owned(),
        )),
    );
    let explosion = make(&dom, "Explosion", &workspace, "Explosion");
    set(&explosion, "Position", Variant::Vector3(Vector3::ZERO));
    set(&explosion, "BlastRadius", Variant::Float32(4.0));
    set(&explosion, "ExplosionType", Variant::Enum(EnumValue(0)));
    set(&explosion, "Visible", Variant::Bool(true));

    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine.advance(DT);
    let lines: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(lines, vec!["ClientHit 1.500".to_owned()]);
    assert!(
        engine.effects().borrow().frame().bursts().count() >= 1,
        "the detonation queues a client burst"
    );
    let snapshot = engine
        .build_snapshot(&settings())
        .expect("the camera produces a snapshot");
    let burst = snapshot
        .effects
        .iter()
        .find(|draw| draw.path.ends_with(".Explosion"))
        .expect("burst draw item");
    assert!(burst.texture.is_some());
    assert_eq!(burst.triangle_count(), 2);
    let _ = part;
}
