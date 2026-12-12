// Glass: screen-space refraction with depth rejection, tint and absorption.
//
// Behavioural model taken from the reference's glass family
// (`DefaultUnifiedGlassFS`, `DefaultUnifiedGlassTintFS`,
// `DefaultUnifiedGlassTransparentFS`; see docs/spec/render.md sections 1 and
// 5): the refracting layer reads the resolved scene colour, displaces the
// sample along the projected refraction chord, and rejects samples that sit in
// front of the glass surface. The tint layer is folded into this pass.
//
// The pass has no depth attachment: hardware depth testing is replaced by the
// manual test below, because the scene depth buffer has to be readable as a
// texture to reject occluded samples. The scene colour of the frame is copied
// into an offscreen target before this pass starts, so glass sees every
// surface drawn before it and never its own output.

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,      // xyz, w exposure scale
    sun_direction: vec4<f32>,        // xyz, w visibility
    moon_direction: vec4<f32>,       // xyz, w visibility
    sun_radiance: vec4<f32>,         // rgb
    moon_radiance: vec4<f32>,        // rgb
    sun_color: vec4<f32>,            // rgb
    ambient: vec4<f32>,              // rgb, w ambient-occlusion intensity
    outdoor_ambient: vec4<f32>,      // rgb, w global-shadows flag
    color_shift_top: vec4<f32>,      // rgb
    color_shift_bottom: vec4<f32>,   // rgb
    fog_color: vec4<f32>,            // rgb, w fog exp2 start term
    fog_params: vec4<f32>,
    atmosphere_color: vec4<f32>,     // rgb, w offset
    atmosphere_decay: vec4<f32>,     // rgb, w glare
    atmosphere_params: vec4<f32>,    // haze, environment diffuse, specular, specular flag
    shadow_params: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,
    lighting_params: vec4<f32>,
    sky_params: vec4<f32>,
    water_params: vec4<f32>,         // wave size, wave speed, reflectance, time
    sky_orientation: mat3x3<f32>,
    sky_celestial: vec4<f32>,
};

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,       // rgb, w opacity
    material: vec4<f32>,     // roughness, metalness, reflectance, response
    emission: vec4<f32>,     // rgb, w unlit flag
    emissive: vec4<f32>,
    flags: vec4<u32>,
    texture_params: vec4<f32>,  // x atlas layer, y studs per tile, z uv mode
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
// The environment cubemap comes from the frame group so the glass pass keeps
// a small texture budget of its own.
@group(0) @binding(6) var env_cube: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;
@group(2) @binding(0) var albedo_texture: texture_2d<f32>;
@group(2) @binding(1) var albedo_sampler: sampler;
@group(3) @binding(0) var scene_color: texture_2d<f32>;
@group(3) @binding(1) var scene_depth: texture_depth_2d;
@group(3) @binding(2) var scene_color_sampler: sampler;
@group(3) @binding(3) var scene_depth_sampler: sampler;

/// Half-width, in UV, of the two depth probes that gate the refraction. The
/// reference's `RefractionBias` runtime global plays this role.
const REFRACTION_PROBE: f32 = 0.008;
/// A depth of `1` is the far plane; beyond this the background counts as empty
/// sky, and a glass surface with nothing behind it shows the sky undisplaced.
const FAR_PLANE_DEPTH: f32 = 0.99999;
/// Refraction chord length in studs at normal incidence, matching the
/// reference's `3 * iorFactor` endpoint construction.
const REFRACTION_CHORD: f32 = 3.0;
/// Per-channel absorption per stud of excess chord. Glass reddens/darkens
/// where the path through it is longer than the straight-through chord.
const ABSORPTION_SCALE: f32 = 0.35;
/// The largest screen-space refraction displacement, in UV.
const MAX_DISPLACEMENT: f32 = 0.12;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
};

struct GlassOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> GlassOutput {
    let world = draw.model * vec4<f32>(input.position, 1.0);
    var output: GlassOutput;
    output.clip_position = frame.view_proj * world;
    output.world_position = world.xyz;
    output.world_normal = normalize(draw.normal_matrix * input.normal);
    output.uv = input.uv;
    return output;
}

/// The screen UV a world point projects to.
fn project_uv(point: vec3<f32>) -> vec2<f32> {
    let clip = frame.view_proj * vec4<f32>(point, 1.0);
    let ndc = clip.xy / max(clip.w, 1.0e-6);
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

/// The camera distance of the nearest opaque surface at `uv`, or a negative
/// value when nothing was drawn there.
fn background_distance(uv: vec2<f32>) -> f32 {
    let depth = textureSampleLevel(
        scene_depth,
        scene_depth_sampler,
        clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
        0,
    );
    if depth >= FAR_PLANE_DEPTH {
        return -1.0;
    }
    // Window-space depth is the NDC z, so the inverse view-projection
    // recovers the world position of that surface exactly.
    let clip = frame.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let world = clip.xyz / clip.w;
    return length(world - frame.camera_position.xyz);
}

/// The environment radiance along `direction`: the real skybox when the host
/// supplied one, the procedural gradient otherwise. Same model as
/// `scene.wgsl`'s `environment_radiance`.
fn glass_environment(direction: vec3<f32>) -> vec3<f32> {
    let sun_direction = normalize(frame.sun_direction.xyz);
    let moon_direction = normalize(frame.moon_direction.xyz);
    if frame.sky_celestial.z >= 0.5 {
        let rotated = normalize(frame.sky_orientation * direction);
        let sample = textureSampleLevel(env_cube, sky_sampler, rotated, 0.0).rgb;
        return sample * sample;
    }
    return procedural_sky(
        direction,
        sun_direction,
        moon_direction,
        frame.sun_color.rgb,
        frame.sun_direction.w,
        frame.moon_direction.w,
        frame.sky_params.x,
        frame.sky_params.y,
        frame.sky_celestial.x,
        frame.sky_celestial.y,
    );
}

/// The frame fog model, shared with `scene.wgsl`, applied in scene-referred
/// radiance units.
fn fogged(radiance: vec3<f32>, world_position: vec3<f32>) -> vec3<f32> {
    let distance = length(world_position - frame.camera_position.xyz);
    if frame.fog_params.y >= 0.5 {
        let x = max(0.0, distance - frame.fog_params.z);
        let tau = frame.fog_params.w * x / 1000.0;
        let scatter = clamp((1.0 - exp(-tau)) * (1.0 - frame.atmosphere_color.w), 0.0, 1.0);
        let to_fragment = normalize(world_position - frame.camera_position.xyz);
        let cos_sun = dot(to_fragment, normalize(frame.sun_direction.xyz));
        let away = 0.5 * (1.0 - max(cos_sun, 0.0));
        let decay_mix = away * clamp(frame.atmosphere_params.x + frame.atmosphere_decay.w, 0.0, 1.0);
        var tint = mix(frame.atmosphere_color.rgb, frame.atmosphere_decay.rgb, decay_mix);
        let haze = 1.0 - exp(-frame.atmosphere_params.x * x / 1000.0);
        tint = mix(tint, frame.atmosphere_color.rgb, haze);
        let glare = frame.atmosphere_decay.w * pow(max(cos_sun, 0.0), 8.0) * scatter;
        return mix(radiance, tint, scatter) + frame.sun_color.rgb * glare * 0.25;
    }
    let visibility = fog_visibility(distance, frame.fog_params.x, frame.fog_color.w);
    return apply_fog(radiance, frame.fog_color.rgb, visibility);
}

@fragment
fn fs_main(
    input: GlassOutput,
    @builtin(front_facing) front_facing: bool,
) -> @location(0) vec4<f32> {
    // In the fragment stage `input.clip_position` holds the framebuffer
    // position, so `z` is this fragment's window-space depth.
    let own_depth = input.clip_position.z;
    let uv = project_uv(input.world_position);
    // Manual depth test: drop fragments hidden behind opaque geometry.
    let occluder_depth = textureSampleLevel(
        scene_depth,
        scene_depth_sampler,
        clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
        0,
    );
    if occluder_depth < own_depth - 1.0e-5 {
        discard;
    }
    let opacity = clamp(draw.albedo.w, 0.0, 1.0);
    let face = select(-1.0, 1.0, front_facing);
    let n = normalize(input.world_normal) * face;
    let eye = frame.camera_position.xyz - input.world_position;
    let surface_distance = max(length(eye), 1.0e-3);
    let v = eye / surface_distance;
    let n_dot_v = max(dot(n, v), 1.0e-4);
    // The tint layer (`DefaultUnifiedGlassTintFS`) mixes the part colour in at
    // twice the surface opacity, and the refraction strength grows as the
    // surface gets more opaque (`mix(0.66, 1, (1 - opacity)^2)`).
    let tint_weight = clamp(opacity * 2.0, 0.0, 1.0);
    let opaque_fraction = 1.0 - opacity;
    let ior_factor = mix(0.66, 1.0, opaque_fraction * opaque_fraction);
    // The chord is the reference's `3 * ior / dot(eye, normal)`: the eye
    // length cancels, so it is a fixed 3-stud path that lengthens at grazing
    // incidence. It is capped where the reference would let it grow without
    // bound, and the endpoint pulls back along the inside normal.
    let chord = clamp(
        REFRACTION_CHORD * ior_factor / max(n_dot_v, 0.25),
        0.0,
        REFRACTION_CHORD * 2.0,
    );
    let refracted_point = input.world_position
        - v * chord
        - n * (REFRACTION_CHORD * (1.0 - ior_factor));
    let refracted_uv = project_uv(refracted_point);
    // The projected displacement fades to zero towards the screen edges so a
    // refraction never wraps the sample across the viewport.
    let radial = clamp(
        vec2<f32>(1.0) - (refracted_uv - vec2<f32>(0.5)) * (refracted_uv - vec2<f32>(0.5)) * 4.0,
        vec2<f32>(0.0),
        vec2<f32>(1.0),
    );
    let raw_displacement = (refracted_uv - uv) * radial;
    // Bound the screen displacement so a grazing chord cannot sample across
    // the frame; the depth gate below still decides whether it applies.
    let magnitude = length(raw_displacement);
    let displacement = select(
        raw_displacement,
        raw_displacement * (MAX_DISPLACEMENT / max(magnitude, 1.0e-6)),
        magnitude > MAX_DISPLACEMENT,
    );
    // Depth gate: the offset only applies when the background sits far enough
    // behind the surface. Nothing behind the surface means no displacement at
    // all, so a glass shell against the sky shows the sky undisplaced.
    let behind = min(
        background_distance(uv + vec2<f32>(REFRACTION_PROBE)),
        background_distance(uv - vec2<f32>(REFRACTION_PROBE)),
    );
    var gate = 0.0;
    if behind >= 0.0 {
        gate = clamp(behind - surface_distance, 0.0, 1.0);
    }
    let displaced_uv = clamp(uv + displacement * gate, vec2<f32>(0.0), vec2<f32>(1.0));
    // Reject a displaced sample that lies in front of the glass: falling back
    // to the unrefracted position keeps occluders from bleeding inwards.
    let displaced_depth = textureSampleLevel(scene_depth, scene_depth_sampler, displaced_uv, 0);
    let sample_uv = select(uv, displaced_uv, displaced_depth >= own_depth - 1.0e-5);
    let exposure = max(frame.camera_position.w, 1.0e-6);
    let background = textureSampleLevel(scene_color, scene_color_sampler, sample_uv, 0).rgb
        / exposure;
    // Authored colours and colour maps are gamma-2 encoded (`(2 * colour)^2`).
    let encoded = draw.albedo.rgb * textureSample(albedo_texture, albedo_sampler, input.uv).rgb;
    let glass_colour = encoded * encoded;
    let tint = mix(vec3<f32>(1.0), glass_colour, vec3<f32>(tint_weight));
    // Absorption grows with the excess chord: at normal incidence the
    // transmittance is one, and grazing paths darken and saturate towards the
    // glass colour's complement.
    let thickness = max(chord / REFRACTION_CHORD - 1.0, 0.0);
    let absorption = (vec3<f32>(1.0) - glass_colour) * ABSORPTION_SCALE;
    let transmittance = exp(-absorption * thickness);
    var radiance = background * tint * transmittance;
    // Fresnel reflection of the environment on top of the transmitted image.
    let grazing = 1.0 - n_dot_v;
    let grazing2 = grazing * grazing;
    let fresnel = 0.04 + 0.96 * grazing2 * grazing2 * grazing;
    let environment = glass_environment(reflect(-v, n));
    radiance = radiance + environment * fresnel * tint_weight;
    radiance = fogged(radiance, input.world_position);
    // Glass replaces the pixel: the RGB already holds the refracted scene.
    return vec4<f32>(radiance * exposure, 1.0);
}
