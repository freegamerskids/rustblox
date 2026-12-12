// Terrain grass shadow caster: the blade vertex displacement only.
//
// The reference casts grass into the sun shadow map with `GrassShadowVS_`
// (see docs/spec/render.md section 2.14); the blade mesh and the wind model
// here are the same as `grass.wgsl`, so the shadow of a blade bends with the
// blade.

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
};

struct GrassUniforms {
    camera_position: vec4<f32>,
    wind_direction: vec4<f32>,
    wind_params: vec4<f32>,
    blade_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> shadow: ShadowUniforms;
@group(1) @binding(0) var<uniform> blade: GrassUniforms;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) lateral: vec2<f32>,
    @location(2) color: vec3<f32>,
    @location(3) params: vec4<f32>,
};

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

fn grass_point(input: VertexInput) -> vec3<f32> {
    let height = input.params.x;
    let corner = input.params.y;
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
    let field = grass_wind_field(input.position.xz + direction.xz * travel * 2.0);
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
    return base + vec3<f32>(0.0, height * tip, 0.0) + bend + lateral * offset;
}

@vertex
fn vs_main(input: VertexInput) -> @builtin(position) vec4<f32> {
    let world = grass_point(input);
    return shadow.light_view_proj * vec4<f32>(world, 1.0);
}
