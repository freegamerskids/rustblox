// Volumetric cloud layer.
//
// Modelled on the reference cloud family (`CloudsWindFS`, `CloudsDistFS`,
// `CloudsBsmFS`, `CloudsCompFS`): the reference intersects a spherical shell,
// thresholds a distance field by coverage, erodes the edge with two detail
// octaves, shadows the sun with a Beer shadow map and integrates the layer
// with Beer-Lambert extinction. We project the view ray onto a flat layer
// and store the lit result as a premultiplied colour plus coverage in a
// half-resolution target that the scene composite tents up.
//
// This pass is authored for rustblox. The reference samples baked cloud
// distance-field, detail and advection textures; we sample our own
// deterministic 3D value-noise volume (see gpu/clouds.rs): red is the billow
// field, green and blue are two detail octaves, alpha is a broad weather
// field. The pass ignores scene geometry: the composite runs over the sky
// colour before any geometry is drawn, so clouds lie behind everything and
// occlude nothing.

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
// the field tiles without a seam; a second baked domain warp, the alpha
// weather field and the view-direction warp below break up the repeat.
const NOISE_PERIOD: f32 = 4400.0;
// Optical depth of a fully covered column at Density = 1.
const EXTINCTION: f32 = 44.0;
// Ray-march samples through the slab. The reference uploads this as the
// quality uniform (10 to 46); ours is fixed for a deterministic capture.
// Each step reads the billow volume and a fine octave; only inside cloud it
// adds a sunward sample for the self-shadow. The pass runs at half
// resolution, which pays for the extra taps and matches the reference chain.
const STEPS: i32 = 30;
// Coverage fades out over this elevation band so the layer melts into the
// sky instead of ending on the projected horizon line. The reference
// discards rays below the shell and blends cloud colour into the
// prefiltered environment by distance; this band is the same soft landing
// in view-elevation space.
const HORIZON_START: f32 = 0.012;
const HORIZON_FADE: f32 = 0.16;

// The noise sample coordinate for one height inside the slab. The elevation
// clamp keeps the projected coordinate finite at the horizon, where the
// pattern would otherwise alias into a single band; the horizon fade hides
// that band.
fn cloud_coordinate(
    direction: vec3<f32>,
    height: f32,
    advect: vec2<f32>,
    warp: vec2<f32>,
) -> vec3<f32> {
    let elevation = max(direction.y, 0.035);
    let distance = (LAYER_HEIGHT + height * SLAB_THICKNESS) / elevation;
    let horizontal = direction.xz * (distance / NOISE_PERIOD) + advect + warp;
    // The vertical shear makes the slab lean with height, the same wind-tilt
    // the reference's advection texture provides.
    let sheared = horizontal + vec2<f32>(0.02, 0.0) * height;
    return vec3<f32>(sheared.x, sheared.y, height * 0.16);
}

// The scalar cloud thickness field at one volume sample. Red is the large
// billow; green and blue are finer detail octaves. Adding the detail to the
// field (rather than to the density afterwards) is what softens the edge:
// near the coverage threshold the margin crosses zero through the detail
// field, so the silhouette feathers instead of clamping like a mask.
fn cloud_field(volume: vec4<f32>, detail: f32) -> f32 {
    return volume.r
        + (volume.g - 0.5) * 0.58 * detail
        + (volume.b - 0.5) * 0.36 * detail;
}

// Density formed by thresholding the field against the weather-modulated
// coverage. A finite threshold width replaces the hard clamp: cloud bodies
// saturate, rims stay partially dense, and the vertical window rounds the
// slab's top and bottom instead of leaving a flat ceiling.
fn cloud_density(field: f32, cover: f32, height: f32) -> f32 {
    let margin = cover - field;
    let width = 0.055 + 0.110 * clamp(cover, 0.0, 1.0);
    let body = clamp(margin / width, 0.0, 1.0);
    let profile = smoothstep(0.02, 0.22, height) * smoothstep(1.0, 0.70, height);
    return body * profile * cloud.params.y;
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
    // smoothly instead of ending on a hard line. A zero cover or density is
    // also an exact early out so a disabled layer composited over the sky
    // cannot change a byte.
    if direction.y <= 0.0 || cloud.params.x <= 0.0 || cloud.params.y <= 0.0 {
        return vec4<f32>(0.0);
    }

    let sun_length = length(frame.sun_direction.xyz);
    let sun_dir = select(
        vec3<f32>(0.0, 1.0, 0.0),
        frame.sun_direction.xyz / max(sun_length, 1.0e-4),
        sun_length > 1.0e-4,
    );
    let sun_radiance = frame.sun_radiance.rgb;
    let ambient = cloud_ambient();
    let advect = (cloud.wind.xy * cloud.params.z + cloud.wind.zw) / NOISE_PERIOD;
    let detail = cloud.params.w;

    // A slow warp that is not locked to the noise volume's repeat. The
    // volume wraps every NOISE_PERIOD studs, so a field visible more than
    // once across the sky repeats its cell layout; displacing the sample by
    // a long-period function of the view direction gives each repeat a
    // different bend without a second volume tap. The same warp is applied
    // at every height, so the column stays coherent.
    let warp = vec2<f32>(
        sin(direction.x * 6.1 + direction.z * 3.7),
        cos(direction.z * 5.3 - direction.x * 2.9),
    ) * 0.060;
    // Broad weather drift over the sky: two low-frequency gradients make
    // one side of the view broken and the other nearly overcast, which also
    // stops the repeating cells from reading as one tile.
    let drift = 0.5
        + 0.5
            * sin(direction.x * 4.7 + direction.z * 3.3 + 1.7)
            * sin(direction.z * 5.9 - direction.x * 2.6 + 0.4);
    let cover_scale = mix(0.74, 1.20, drift);

    // A deterministic per-pixel ray start offset. The reference jitters the
    // ray with a blue-noise tap; interleaved-gradient noise does the same
    // job for a fixed frame and keeps a 30-step march from banding.
    let dither = fract(
        52.9829189 * fract(dot(input.position.xy, vec2<f32>(0.06711056, 0.00583715))),
    );

    // Sunward offset of the shadow sample, in noise units. A low sun rakes
    // farther through the layer, so the lookup reaches farther horizontally.
    let sun_offset = vec3<f32>(
        sun_dir.x,
        sun_dir.z,
        sun_dir.y * 0.35,
    ) * (0.022 + 0.020 * (1.0 - clamp(sun_dir.y, 0.0, 1.0)));
    let sun_elevation = max(sun_dir.y, 0.12);

    var transmittance = 1.0;
    var color = vec3<f32>(0.0);
    var optical_depth = 0.0;
    var edge_noise = 0.0;
    for (var i = 0; i < STEPS; i = i + 1) {
        let height = (f32(i) + dither) / f32(STEPS);
        let coordinate = cloud_coordinate(direction, height, advect, warp);
        let volume = textureSampleLevel(cloud_noise, cloud_noise_sampler, coordinate, 0.0);
        if i == 0 {
            // The first sample also sets the horizon fade's per-column
            // offset, so the layer's lower boundary follows cloud clusters
            // instead of one elevation line.
            edge_noise = (volume.r - 0.5) * 0.07 + (volume.a - 0.5) * 0.05;
        }
        // Broad weather modulation: the alpha channel lowers or raises the
        // threshold over large regions, so identical noise cells do not all
        // produce the same cloud and the layer stops reading as one tile.
        let cover = clamp(cloud.params.x * cover_scale + (volume.a - 0.5) * 0.20, 0.0, 1.0);
        // The reference samples its detail texture at two frequencies. The
        // first octave is baked into green and blue; this second tap reads
        // the same volume at 2.35x scale so the coverage threshold crosses a
        // finer field. That is what feathers the silhouette instead of
        // leaving the large billow's angular edge.
        let fine = textureSampleLevel(
            cloud_noise,
            cloud_noise_sampler,
            coordinate * 2.35 + vec3<f32>(0.17, 0.31, 0.53),
            0.0,
        );
        let fine_erosion = (fine.g - 0.5) * 0.35 * detail;
        let field = cloud_field(volume, detail) + fine_erosion;
        let density = cloud_density(field, cover, height);
        if density > 0.0 {
            // Second tap only inside cloud: the same volume sampled a little
            // farther toward the sun. The margin difference makes the
            // sun-facing side brighter than the side the sun has to cross
            // the cell to reach, the local stand-in for the reference's Beer
            // shadow map.
            let sun_volume = textureSampleLevel(
                cloud_noise,
                cloud_noise_sampler,
                coordinate + sun_offset,
                0.0,
            );
            let sun_margin = cover - (cloud_field(sun_volume, detail) + fine_erosion);
            let margin = cover - field;
            let facing = clamp(0.5 + (margin - sun_margin) * 3.4, 0.0, 1.0);
            // Thickness of cloud between the sample and the sun: the sunward
            // margin, weighted by how much of the column remains above the
            // sample and stretched by the sun's elevation. Both terms stay
            // in a bounded range; the reference's BSM shadow behaves the
            // same way, which is why its clouds keep warm sun on the lit
            // side instead of turning uniformly grey.
            let above = clamp(sun_margin, 0.0, 1.0) * (1.0 - height);
            let shadow = (1.0 - facing) * 0.90 + above * 1.70 / sun_elevation;
            let sun_light = exp(-1.55 * shadow)
                * (0.42 + 0.58 * smoothstep(0.0, 0.85, height));

            let step_extinction = density * EXTINCTION / f32(STEPS);
            let step_transmittance = exp(-step_extinction);
            let view_optical = optical_depth;
            let mu = dot(direction, sun_dir);
            // Broad forward lobe plus a shallow back lobe, fitted to the
            // reference's 48-entry phase table: strong when looking toward
            // the sun, a soft tail away from it. Thin parts of the column
            // add the silver lining the reference gets from its sharp
            // forward lobe: a sun-facing rim glows brighter than the body.
            let forward = pow(max(mu, 0.0), 5.0);
            let phase = 0.55
                + 1.45 * forward
                + 0.12 * pow(max(-mu, 0.0), 3.0)
                + 0.55 * pow(max(mu, 0.0), 3.0) * (1.0 - clamp(density, 0.0, 1.0));
            let direct = sun_radiance * phase * sun_light;
            // The shadowed side is lit by the same sky ambient the surfaces
            // receive, cooled slightly and occluded by the cloud above it.
            let ambient_visibility = exp(-0.30 * view_optical)
                * (0.34 + 0.66 * height);
            let sky_term = ambient * vec3<f32>(0.72, 0.84, 1.05) * ambient_visibility;
            let lit = cloud.color.rgb * (direct + sky_term);
            color += lit * (1.0 - step_transmittance) * transmittance;
            transmittance *= step_transmittance;
            optical_depth += step_extinction;
            if transmittance < 0.01 {
                break;
            }
        }
    }

    // The fade's end rises and falls with the weather drift and with the
    // field of the first march sample, so the lower boundary of the layer is
    // ragged instead of one straight band.
    let fade_end = HORIZON_FADE + (drift - 0.5) * 0.16 + edge_noise;
    let horizon = smoothstep(HORIZON_START, fade_end, direction.y);
    let coverage = (1.0 - transmittance) * horizon;
    let exposure = frame.camera_position.w;
    let moon_length = length(frame.moon_direction.xyz);
    let moon_dir = select(
        -sun_dir,
        frame.moon_direction.xyz / max(moon_length, 1.0e-4),
        moon_length > 1.0e-4,
    );
    let sky_color = sky_radiance(direction, sun_dir, moon_dir) * exposure;
    // Near the horizon the projected field compresses into thin streaks and
    // the reference fades cloud colour toward the prefiltered environment by
    // distance. Blending both radiance and coverage toward the sky makes the
    // layer dissolve without a hard boundary and leaves no grey band.
    let horizon_blend = 1.0 - smoothstep(0.03, fade_end + 0.10, direction.y);
    let veiled = mix(color * exposure, sky_color * coverage, horizon_blend);
    let haze = clamp(
        frame.atmosphere_params.x * (1.0 - smoothstep(0.0, 0.45, direction.y)),
        0.0,
        0.85,
    );
    let hazed = mix(veiled, frame.atmosphere_color.rgb * exposure * coverage, haze);
    return vec4<f32>(hazed, coverage);
}
