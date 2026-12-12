// ForceField: an animated hexagon shell over a Fresnel rim.
//
// Behavioural model from the reference's `DefaultUnifiedForcefieldFS` (see
// docs/spec/render.md section 5): an additive surface whose coverage is
//
//   rim  = max(1 - clamp(|dot(normal, view)| * 2), pattern)
//   alpha = opacity * max(mix(pattern, 1, rim) * rim, minimum)
//
// with `pattern` a moving highlight band over a hexagon material. The
// reference reads the hexagons from the material's diffuse map and drives the
// band from the global force-field clock; rustblox draws the hexagons itself
// and drives the band from the frame's visual clock, so no Roblox texture is
// needed. The cell value also tints the colour, which is where the
// hex-influenced colour of the reference comes from.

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
    atmosphere_params: vec4<f32>,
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
    material: vec4<f32>,
    emission: vec4<f32>,
    emissive: vec4<f32>,
    flags: vec4<u32>,
    texture_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;
@group(2) @binding(0) var albedo_texture: texture_2d<f32>;
@group(2) @binding(1) var albedo_sampler: sampler;

/// Hexagon circumradius in studs.
const HEX_STUDS: f32 = 1.0;
/// Seconds for one sweep of the highlight band across a hexagon's cell value.
const SWEEP_SECONDS: f32 = 2.5;
/// Width of the highlight band in phase units (the reference uses 13 for the
/// same effect).
const BAND_SHARPNESS: f32 = 8.0;
/// Tiles covered by one full sweep of the band. A smooth diagonal field keeps
/// the band crossing the whole shell, the way the reference's band sweeps
/// across the material texture.
const BAND_PERIOD: f32 = 0.2;
/// Weight of the hexagon body itself. The reference's shell is mostly a
/// Fresnel rim with a faint minimum; adding the pattern body keeps the
/// hexagons readable across a sphere instead of only at its edge.
const PATTERN_BODY: f32 = 0.6;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
};

struct ForceFieldOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> ForceFieldOutput {
    let world = draw.model * vec4<f32>(input.position, 1.0);
    var output: ForceFieldOutput;
    output.clip_position = frame.view_proj * world;
    output.world_position = world.xyz;
    output.world_normal = normalize(draw.normal_matrix * input.normal);
    output.uv = input.uv;
    return output;
}

/// Rounds fractional axial coordinates to the containing hexagon.
fn hex_round(axial: vec2<f32>) -> vec2<f32> {
    let cube = vec3<f32>(axial.x, axial.y, -axial.x - axial.y);
    var rounded = round(cube);
    let diff = abs(rounded - cube);
    if diff.x > diff.y && diff.x > diff.z {
        rounded.x = -rounded.y - rounded.z;
    } else if diff.y > diff.z {
        rounded.y = -rounded.x - rounded.z;
    } else {
        rounded.z = -rounded.x - rounded.y;
    }
    return rounded.xy;
}

/// Pointy-top hexagons of radius `HEX_STUDS`: x is the cell's hashed value in
/// `[0, 1)`, y is the distance from the cell centre to its edge in `[0, 1]`.
fn hex_pattern(uv: vec2<f32>) -> vec2<f32> {
    let axial = vec2<f32>(
        uv.x / (1.7320508 * HEX_STUDS) - uv.y / (3.0 * HEX_STUDS),
        uv.y / (1.5 * HEX_STUDS),
    );
    let cell = hex_round(axial);
    let centre = vec2<f32>(
        1.7320508 * HEX_STUDS * (cell.x + 0.5 * cell.y),
        1.5 * HEX_STUDS * cell.y,
    );
    let local = uv - centre;
    // The three edge-normal families of a pointy-top hexagon.
    let edge = max(
        abs(local.x),
        max(
            abs(0.5 * local.x + 0.8660254 * local.y),
            abs(-0.5 * local.x + 0.8660254 * local.y),
        ),
    ) / (0.8660254 * HEX_STUDS);
    return vec2<f32>(hash21(cell + vec2<f32>(0.37, 0.71)), clamp(edge, 0.0, 1.0));
}

@fragment
fn fs_main(
    input: ForceFieldOutput,
    @builtin(front_facing) front_facing: bool,
) -> @location(0) vec4<f32> {
    let opacity = clamp(draw.albedo.w, 0.0, 1.0);
    let face = select(-1.0, 1.0, front_facing);
    let n = normalize(input.world_normal) * face;
    let v = normalize(frame.camera_position.xyz - input.world_position);
    let uv = planar_uv(input.world_position, n, HEX_STUDS);
    let hex = hex_pattern(uv);
    // The sweep is the reference's `GlobalForceFieldTime` band: a bright band
    // crosses the shell and cycles with the global clock.
    let sweep = fract(frame.water_params.w / SWEEP_SECONDS);
    let phase = fract((uv.x + uv.y) * BAND_PERIOD);
    let band = 1.0 - clamp(abs(phase - sweep) * BAND_SHARPNESS, 0.0, 1.0);
    let border = smoothstep(0.82, 1.0, hex.y);
    let fill = 0.35 + 0.25 * hex.x;
    let pattern = max(max(band, border), fill);
    let rim = max(1.0 - clamp(abs(dot(n, v)) * 2.0, 0.0, 1.0), pattern);
    // The reference's shell term with our added hexagon body.
    let shell = mix(pattern, 1.0, rim) * rim;
    let coverage = clamp(
        opacity * (max(shell, 0.05) + PATTERN_BODY * pattern),
        0.0,
        1.0,
    );
    // Authored colours are gamma-2 encoded (`(2 * colour)^2`), and the
    // hexagon cell tints the colour so neighbouring cells read apart.
    let encoded = draw.albedo.rgb * textureSample(albedo_texture, albedo_sampler, input.uv).rgb;
    let decoded = encoded * encoded;
    let cell_tint = mix(0.7, 1.15, hex.x);
    let distance = length(input.world_position - frame.camera_position.xyz);
    let visibility = fog_visibility(distance, frame.fog_params.x, frame.fog_color.w);
    let radiance = apply_fog(decoded * cell_tint, frame.fog_color.rgb, visibility);
    let exposure = frame.camera_position.w;
    // Additive blend: the source colour already carries its coverage.
    return vec4<f32>(radiance * exposure * coverage, coverage);
}
