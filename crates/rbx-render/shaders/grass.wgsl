// Animated terrain grass blades: vertex sway and two-sided grass shading.
//
// Modelled on the reference grass pass family (`GrassVSUnified`,
// `GrassFSUnified`, `GrassHQVSWindDepth`, `GrassVSDepth`, `GrassShadowVS_`,
// `GrassShadowPS_`) as recorded in docs/spec/render.md section 2.14: blades
// are placed by `grass.rs` on the terrain mesh, and this shader adds the
// wind-driven displacement, the fade distance, and two-sided grass lighting.
//
// The wind model is the reference structure expressed in the shader: a
// per-frame wind direction and an advancing, gusting lattice offset feed a
// smooth hash field (`GrassVSUnified` CB2[2]/CB2[3]); the field's value moves
// the blade along the wind, weighted by the square of the vertex's height
// fraction so the base stays planted. The reference's shader moves whole
// blades; weighting by height keeps blades rooted on sloped terrain.
//
// The grass vertex colours are already gamma-2 palette colours, like
// `terrain.wgsl`, and the diffuse tile is gamma-2 decoded the same way.

struct LocalLight {
    position: vec4<f32>,
    axis: vec4<f32>,
    color: vec4<f32>,
    corner: vec4<f32>,
    u_axis: vec4<f32>,
    v_axis: vec4<f32>,
    padding: vec4<f32>,
};

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,
    sun_direction: vec4<f32>,
    moon_direction: vec4<f32>,
    sun_radiance: vec4<f32>,
    moon_radiance: vec4<f32>,
    sun_color: vec4<f32>,
    ambient: vec4<f32>,
    outdoor_ambient: vec4<f32>,
    color_shift_top: vec4<f32>,
    color_shift_bottom: vec4<f32>,
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    atmosphere_color: vec4<f32>,
    atmosphere_decay: vec4<f32>,
    atmosphere_params: vec4<f32>,
    shadow_params: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,
    lighting_params: vec4<f32>,
    sky_params: vec4<f32>,
    water_params: vec4<f32>,
    sky_orientation: mat3x3<f32>,
    sky_celestial: vec4<f32>,
};

struct GrassUniforms {
    camera_position: vec4<f32>,
    wind_direction: vec4<f32>,
    wind_params: vec4<f32>,
    blade_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
@group(0) @binding(4) var shadow_transmittance: texture_2d<f32>;
@group(0) @binding(5) var shadow_transmittance_sampler: sampler;
@group(0) @binding(10) var material_diffuse: texture_2d_array<f32>;
@group(0) @binding(13) var material_sampler: sampler;
@group(1) @binding(0) var<uniform> blade: GrassUniforms;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) lateral: vec2<f32>,
    @location(2) color: vec3<f32>,
    @location(3) params: vec4<f32>,  // height, corner, material layer, phase
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) blade_normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) material: f32,
    @location(4) tip: f32,
    @location(5) phase: f32,
};

// The reference grass wind field: a hashed lattice sampled with smoothstep
// interpolation. The lattice advances with the wind offset, so the field's
// value changes as the wind travels.
fn grass_cell_hash(cell: vec2<f32>) -> f32 {
    let seed = cell * vec2<f32>(0.3183099, 0.3678794) + vec2<f32>(0.71, 0.113);
    return fract(seed.x * seed.y * (seed.x + seed.y) * 50.0);
}

fn grass_wind_field(point: vec2<f32>) -> f32 {
    let cell = floor(point);
    let fraction = fract(point);
    let smoothed = fraction * fraction * (3.0 - 2.0 * fraction);
    let minimum = mix(
        grass_cell_hash(cell),
        grass_cell_hash(cell + vec2<f32>(1.0, 0.0)),
        smoothed.x,
    );
    let maximum = mix(
        grass_cell_hash(cell + vec2<f32>(0.0, 1.0)),
        grass_cell_hash(cell + vec2<f32>(1.0, 1.0)),
        smoothed.x,
    );
    return mix(minimum, maximum, smoothed.y) * 2.0 - 1.0;
}

/// The world-space point of one blade corner, after wind bend and fade.
///
/// `corner` is `0` (base-left), `1` (base-right) or `2` (tip); `side` places a
/// base vertex across the blade's two-sided plane.
fn grass_point(input: VertexInput, corner: f32, side: f32) -> vec3<f32> {
    let height = input.params.x;
    let phase = input.params.w;
    let lateral = normalize(vec3<f32>(input.lateral.x, 0.0, input.lateral.y));
    let half_width = height * 0.09;
    let offset = select(0.0, (corner - 0.5) * 2.0 * half_width, corner < 1.5);

    let time = blade.wind_params.w;
    let direction = normalize(vec3<f32>(
        blade.wind_direction.x,
        0.0,
        blade.wind_direction.z,
    ));
    let travel = blade.wind_params.x * time
        + blade.wind_params.y * sin(blade.wind_params.z * time * 6.2831853);
    let lattice = input.position.xz + direction.xz * travel * 2.0;
    let field = grass_wind_field(lattice);
    let flutter = sin(time * 2.3 + phase * 6.2831853) * 0.35;
    let sway = direction * (field + flutter) * blade.blade_params.z;
    let lean = direction * blade.wind_direction.w;
    let tip = select(0.0, 1.0, corner > 1.5);
    // A per-blade static tilt across the blade plane keeps a field from
    // reading as vertical needles and tips the shading normal toward the sky.
    let across = vec3<f32>(-lateral.z, 0.0, lateral.x);
    let tilt = across * (phase - 0.5) * 0.7 * height;
    let bend = (sway + lean) * tip * tip * height + tilt * tip * tip;

    let camera_distance = length(input.position.xz - blade.camera_position.xz);
    let fade = smoothstep(
        0.0,
        1.0,
        1.0 - (blade.blade_params.x - camera_distance) / max(blade.blade_params.y, 0.05),
    );
    let base = input.position - vec3<f32>(0.0, fade * height, 0.0);
    return base + vec3<f32>(0.0, height * tip, 0.0) + bend + lateral * (side * offset);
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let corner = input.params.y;
    let world = grass_point(input, corner, 1.0);
    // Every vertex shares the blade's flat normal, built from the bent centre
    // line rather than from this corner's offset.
    let lateral = normalize(vec3<f32>(input.lateral.x, 0.0, input.lateral.y));
    let axis = grass_point(input, 2.0, 0.0) - grass_point(input, 0.0, 0.0);
    var normal = cross(lateral, axis);
    if length(normal) < 1.0e-5 {
        normal = lateral;
    }
    var output: VertexOutput;
    output.clip_position = frame.view_proj * vec4<f32>(world, 1.0);
    output.world_position = world;
    output.blade_normal = normalize(normal);
    output.color = input.color;
    output.material = input.params.z;
    output.tip = select(0.0, 1.0, corner > 1.5);
    output.phase = input.params.w;
    return output;
}

fn sun_visibility(position: vec3<f32>) -> f32 {
    if frame.shadow_params.y < 0.5 {
        return 1.0;
    }
    let biased = position + vec3<f32>(0.0, 0.05, 0.0);
    let clip = frame.light_view_proj * vec4<f32>(biased, 1.0);
    if clip.w <= 0.0 {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return 1.0;
    }
    // A five-tap EVSM reconstruction, matching the terrain shadow model but
    // cheaper: blades are thin and their shadow is filtered by the map.
    let radius = max(frame.shadow_params.x, 1.0) * frame.shadow_params.z;
    let reference = evsm_moment(ndc.z - 0.0015);
    var visibility = 0.0;
    var taps = array<vec2<f32>, 5>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.64, -0.41),
        vec2<f32>(-0.41, 0.64),
        vec2<f32>(-0.64, -0.64),
        vec2<f32>(0.41, 0.41),
    );
    for (var i = 0u; i < 5u; i = i + 1u) {
        let sample_uv = uv + taps[i] * radius;
        let moment = evsm_moment(
            textureSampleLevel(shadow_map, shadow_sampler, sample_uv, 0),
        );
        // The transmittance texture stores the fraction of light that passes
        // through translucent casters; blades sample the same one-tap value.
        let transmittance = textureSampleLevel(
            shadow_transmittance,
            shadow_transmittance_sampler,
            sample_uv,
            0,
        ).r;
        visibility = visibility + evsm_visibility(moment, moment * moment, reference)
            * clamp(transmittance, 0.0, 1.0);
    }
    return visibility / 5.0;
}

fn ambient_irradiance(normal: vec3<f32>) -> vec3<f32> {
    let shift = frame.lighting_params.y * frame.color_shift_top.rgb
        * max(normal.y, 0.0) * 0.25;
    return min(
        frame.ambient.rgb * frame.ambient.w
            + sky_irradiance(normal) * frame.atmosphere_params.y,
        vec3<f32>(frame.lighting_params.w),
    ) + shift;
}

/// The reference grass wrap term: `clamp((abs(dot) + 0.9) * 0.526, 0, 1)`.
///
/// The reference lights grass cards from both sides, so an unscattered
/// Lambert term would leave half the blades black.
fn grass_wrap(normal: vec3<f32>, direction: vec3<f32>) -> f32 {
    return clamp((abs(dot(normal, direction)) + 0.9) * 0.526, 0.0, 1.0);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // The reference lights grass cards by their own normal with an absolute
    // dot product. A blade card is a vertical triangle, so its geometric
    // normal is horizontal; leaning the shading normal half-way to the sky
    // keeps a sunlit field from reading as dark spikes while the two-sided
    // absolute dot still lights both faces.
    let normal = normalize(input.blade_normal + vec3<f32>(0.0, 0.6, 0.0));
    let uv = input.world_position.xz / 2.4;
    let tile = sample_atlas(
        material_diffuse,
        material_sampler,
        input.material,
        uv,
    ).rgb;
    // The reference multiplies the per-frame grass colour by the map once. Our
    // palette colour is gamma-2 encoded, so it is squared once and the map is
    // used as the reference uses it.
    var albedo = input.color * input.color * tile;
    // The reference gives the blade tip its own tint; a subtle gradient keeps
    // the silhouette readable against the terrain.
    albedo = albedo * mix(0.82, 1.08, input.tip)
        * (1.0 + (input.phase - 0.5) * 0.12);
    let sun = normalize(frame.sun_direction.xyz);
    let sun_term = grass_wrap(normal, sun) * sun_visibility(input.world_position);
    var radiance = frame.sun_radiance.rgb * sun_term;
    let moon = normalize(frame.moon_direction.xyz);
    radiance = radiance + frame.moon_radiance.rgb * grass_wrap(normal, moon) * 0.6;
    let count = min(frame.light_count.x, 32u);
    for (var i = 0u; i < count; i = i + 1u) {
        let light = lights[i];
        let offset = input.world_position - light.position.xyz;
        let distance = length(offset);
        let range = max(light.position.w, 0.0);
        if range <= 0.0 || distance >= range {
            continue;
        }
        let ratio = distance / range;
        let attenuation = 1.0 - ratio * ratio;
        let falloff = clamp(attenuation * attenuation, 0.0, 1.0);
        let direction = normalize(offset + vec3<f32>(0.0, 1.0e-4, 0.0));
        // Local lights are point lights, so the blade sees the full sphere.
        radiance = radiance
            + light.color.rgb * falloff * grass_wrap(normal, direction);
    }
    var shaded = albedo * (radiance + ambient_irradiance(vec3<f32>(0.0, 1.0, 0.0)));
    let distance = length(input.world_position - frame.camera_position.xyz);
    if frame.fog_params.y >= 0.5 {
        let x = max(0.0, distance - frame.fog_params.z);
        let tau = frame.fog_params.w * x / 1000.0;
        let scatter = clamp(
            (1.0 - exp(-tau)) * (1.0 - frame.atmosphere_color.w),
            0.0,
            1.0,
        );
        shaded = mix(shaded, frame.atmosphere_color.rgb, scatter);
    } else {
        let visibility = fog_visibility(
            distance,
            frame.fog_params.x,
            frame.fog_color.w,
        );
        shaded = apply_fog(shaded, frame.fog_color.rgb, visibility);
    }
    let exposure = frame.camera_position.w;
    return vec4<f32>(shaded * exposure, 1.0);
}
