// Volumetric cloud layer.
//
// Modelled on the reference cloud family (`CloudsWindFS`, `CloudsDistFS`,
// `CloudsBsmFS`, `CloudsCompFS`): the reference intersects a spherical shell,
// thresholds a noise density field by coverage and integrates it with
// Beer-Lambert extinction. We project the view ray onto a flat layer and
// store the lit result as a premultiplied colour plus coverage in a
// full-resolution target.
//
// This pass is authored for rustblox. The reference samples baked cloud
// distance-field, detail and advection textures; we sample our own
// deterministic 3D value-noise volume and derive the field, coverage,
// extinction and scattering from docs/spec/render.md section 2.14. The pass
// ignores scene geometry: the composite runs over the sky colour before any
// geometry is drawn, so clouds lie behind everything and occlude nothing.

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,      // xyz, w exposure scale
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

struct CloudUniforms {
    color: vec4<f32>,   // rgb linear tint, w unused
    params: vec4<f32>,  // cover, density, time, detail strength
    wind: vec4<f32>,    // wind x, wind z, offset x, offset y (studs)
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(6) var env_cube: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;
@group(1) @binding(0) var<uniform> cloud: CloudUniforms;
@group(1) @binding(1) var cloud_noise: texture_3d<f32>;
@group(1) @binding(2) var cloud_noise_sampler: sampler;

// The layer is a horizontal slab high above the camera. The reference uses a
// planet shell at 973/975.5 scaled units with the camera at 971; these
// heights are the same sky-dome projection in world units, tuned for a
// visible layer instead of the reference's scaled atmosphere space.
const LAYER_HEIGHT: f32 = 1200.0;
// Vertical thickness of the slab the ray integrates through. The reference
// shell is 2.5 scaled units out of a 973-unit radius; ours is a thicker
// visible slab so the march crosses cloud cells instead of stacking one
// column, which leaves vertical streaks at grazing angles.
const SLAB_THICKNESS: f32 = 300.0;
// One noise repeat spans this many studs on the layer. The volume wraps, so
// the field tiles without a seam.
const NOISE_PERIOD: f32 = 3000.0;
// Optical depth of a fully covered column at Density = 1.
const EXTINCTION: f32 = 44.0;
// Ray-march samples through the slab. The reference uploads this as the
// quality uniform (10 to 46); ours is fixed for a deterministic capture.
const STEPS: i32 = 32;
const HORIZON_FADE: f32 = 0.14;

fn layer_density(direction: vec3<f32>, height: f32, advect: vec2<f32>) -> f32 {
    // Clamping the elevation keeps the projected coordinate finite at the
    // horizon, where the pattern would otherwise alias into a single band;
    // the atmosphere veil hides that band.
    let elevation = max(direction.y, 0.04);
    let distance = (LAYER_HEIGHT + height * SLAB_THICKNESS) / elevation;
    let horizontal = direction.xz * (distance / NOISE_PERIOD) + advect;
    // The vertical shear makes the slab lean with height, the same wind-tilt
    // the reference's advection texture provides.
    let sheared = horizontal + vec2<f32>(0.02, 0.0) * height;
    let volume = textureSampleLevel(
        cloud_noise,
        cloud_noise_sampler,
        vec3<f32>(sheared.x, sheared.y, height * 0.16),
        0.0,
    );
    // R is the low-frequency warped fBm field, G and B the high-frequency
    // detail that erodes the edges. The reference reads the same roles from
    // its distance-field and detail textures.
    let field = max(
        volume.r
            + cloud.params.w * (volume.g - 0.5)
            + 0.40 * (volume.b - 0.5),
        0.0,
    );
    // A vertical window rounds the slab's top and bottom instead of leaving
    // a flat ceiling. Sharpening the coverage difference carves distinct
    // cloud edges out of the smooth field.
    let profile = smoothstep(0.0, 0.18, height) * smoothstep(1.0, 0.78, height);
    return clamp((cloud.params.x - field) * 3.5, 0.0, 1.0)
        * cloud.params.y
        * profile;
}

fn cloud_ambient() -> vec3<f32> {
    // The same outdoor ambient selection the surface shaders use: the
    // outdoor cube when GlobalShadows is on, otherwise Lighting.Ambient,
    // plus the sky irradiance from EnvironmentDiffuseScale.
    var base = max(frame.outdoor_ambient.rgb, frame.ambient.rgb);
    if frame.outdoor_ambient.w < 0.5 {
        base = frame.ambient.rgb;
    }
    let sky = sky_irradiance(vec3<f32>(0.0, 1.0, 0.0)) * frame.atmosphere_params.y;
    return min(base * frame.ambient.w + sky, vec3<f32>(frame.lighting_params.w));
}

// The sky radiance in a view direction, used to fade the compressed cloud
// band into the sky. This is the scene shader's environment sample: the real
// cubemap when faces are present, the procedural gradient otherwise.
fn sky_radiance(direction: vec3<f32>, sun_dir: vec3<f32>, moon_dir: vec3<f32>) -> vec3<f32> {
    var color: vec3<f32>;
    if frame.sky_celestial.z >= 0.5 {
        let rotated = normalize(frame.sky_orientation * direction);
        let sample = textureSampleLevel(env_cube, sky_sampler, rotated, 0.0).rgb;
        color = sample * sample;
    } else {
        color = procedural_sky(
            direction,
            sun_dir,
            moon_dir,
            frame.sun_color.rgb,
            frame.sun_direction.w,
            frame.moon_direction.w,
            frame.sky_params.x,
            frame.sky_params.y,
            frame.sky_celestial.x,
            frame.sky_celestial.y,
        );
    }
    // Repeat the sky pass's atmosphere veil so the cloud band fades into the
    // colour actually drawn there, not the unveiled cubemap.
    if frame.fog_params.y >= 0.5 && frame.atmosphere_params.x > 0.0 {
        let horizon = 1.0 - clamp(abs(direction.y) * 3.0, 0.0, 1.0);
        let veil = clamp(
            frame.atmosphere_params.x * horizon * (1.0 - frame.atmosphere_color.w),
            0.0,
            0.85,
        );
        color = mix(color, frame.atmosphere_color.rgb, veil);
        let sun_cos = max(dot(direction, sun_dir), 0.0);
        color += frame.sun_color.rgb * frame.atmosphere_decay.w * pow(sun_cos, 32.0) * 0.4;
    }
    return color;
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let ndc = vec2<f32>(input.uv.x * 2.0 - 1.0, 1.0 - input.uv.y * 2.0);
    let near_clip = vec4<f32>(ndc, 0.0, 1.0);
    let far_clip = vec4<f32>(ndc, 1.0, 1.0);
    let near_world = frame.inv_view_proj * near_clip;
    let far_world = frame.inv_view_proj * far_clip;
    let origin = near_world.xyz / near_world.w;
    let far_point = far_world.xyz / far_world.w;
    let direction = normalize(far_point - origin);
    // The reference discards every direction below the cloud shell's
    // horizon; returning a transparent texel lets the tent upsample fade
    // smoothly instead of ending on a hard line.
    if direction.y <= 0.0 {
        return vec4<f32>(0.0);
    }

    let sun_length = length(frame.sun_direction.xyz);
    let sun_dir = select(
        vec3<f32>(0.0, 1.0, 0.0),
        frame.sun_direction.xyz / max(sun_length, 1.0e-4),
        sun_length > 1.0e-4,
    );
    let sun_radiance = frame.sun_radiance.rgb;
    let ambient = cloud_ambient() * 0.90;
    let advect = (cloud.wind.xy * cloud.params.z + cloud.wind.zw) / NOISE_PERIOD;

    var transmittance = 1.0;
    var color = vec3<f32>(0.0);
    var optical_depth = 0.0;
    for (var i = 0; i < STEPS; i = i + 1) {
        let height = (f32(i) + 0.5) / f32(STEPS);
        let density = layer_density(direction, height, advect);
        if density > 0.0 {
            let step_extinction = density * EXTINCTION / f32(STEPS);
            let step_transmittance = exp(-step_extinction);
            let view_optical = optical_depth;
            // Optical depth toward the sun through the part of the column
            // above this sample: the reference reads the same quantity from
            // its Beer shadow map, which we approximate analytically.
            let sun_optical = density * (1.0 - height) * EXTINCTION
                / max(sun_dir.y, 0.18);
            let mu = dot(direction, sun_dir);
            let forward = pow(max(mu, 0.0), 8.0);
            let back = pow(max(-mu, 0.0), 4.0);
            // Fit to the reference's 48-entry scattering table: a peak when
            // looking toward the sun, a shallow tail away from it.
            let phase = 0.22 + 1.9 * forward + 0.12 * back;
            let direct = phase * (
                1.2 * exp(-0.35 * sun_optical)
                + 2.2 * exp(-1.6 * sun_optical) * (0.2 + 0.8 * height)
            );
            let sky_term = ambient * (0.35 + 0.65 * height) * exp(-0.25 * view_optical);
            let lit = cloud.color.rgb * (sun_radiance * direct + sky_term);
            color += lit * (1.0 - step_transmittance) * transmittance;
            transmittance *= step_transmittance;
            optical_depth += step_extinction;
            if transmittance < 0.01 {
                break;
            }
        }
    }

    let coverage = 1.0 - transmittance;
    let horizon = smoothstep(0.015, HORIZON_FADE, direction.y);
    let exposure = frame.camera_position.w;
    // Near the horizon the projected field compresses into thin streaks.
    // Blend the premultiplied cloud into the sky that the scene pass already
    // drew there, which is what the reference's fog and prefiltered-env mix
    // does: the result is the sky colour whether or not a cloud cell covers
    // the pixel. The atmosphere veil then adds the same haze the sky pass
    // applies.
    let moon_length = length(frame.moon_direction.xyz);
    let moon_dir = select(
        -sun_dir,
        frame.moon_direction.xyz / max(moon_length, 1.0e-4),
        moon_length > 1.0e-4,
    );
    let sky_color = sky_radiance(direction, sun_dir, moon_dir) * exposure;
    let horizon_blend = 1.0 - smoothstep(0.02, HORIZON_FADE, direction.y);
    let veiled = mix(color * exposure, sky_color * coverage, horizon_blend);
    let haze = clamp(
        frame.atmosphere_params.x * (1.0 - smoothstep(0.0, 0.4, direction.y)),
        0.0,
        0.85,
    );
    let hazed = mix(veiled, frame.atmosphere_color.rgb * exposure * coverage, haze);
    return vec4<f32>(hazed * horizon, coverage * horizon);
}
