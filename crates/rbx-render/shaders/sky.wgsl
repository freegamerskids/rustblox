// Sky background: a six-face cubemap at infinity, or the procedural gradient
// when no faces are available, plus the sun, moon and star field.
//
// The reference SkyVS/AdvSkyVS multiplies each skybox face by a two-colour
// vertical gradient (`mix(color2, color1, clamp(world_y / 1700))`); SkyFS/
// AdvSkyFS then square the texel (the gamma-2 decode) and apply exposure.
// This pass evaluates the same model by view direction, exposes
// SkyboxOrientation, and applies the Sky properties (CelestialBodiesShown,
// StarCount, SunAngularSize, MoonAngularSize, SunTextureId, MoonTextureId).
//
// Stars follow AdvStarsVS/AdvStarsFS: two-pixel camera-facing sprites with a
// per-star colour. The reference generates the sprites on the CPU from
// StarCount; this pass derives the same deterministic field from a hash of an
// equal-area sphere cell. Sun and moon sprites are camera-facing tangent
// quads at the celestial directions, as in AdvSunVS/AdvSunFS.
// docs/spec/render.md records the mapping and the recovered tint keyframes.

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,      // xyz, w exposure scale
    sun_direction: vec4<f32>,
    moon_direction: vec4<f32>,
    sun_radiance: vec4<f32>,         // rgb radiance, w sky tint top red
    moon_radiance: vec4<f32>,        // rgb radiance, w sky tint top green
    sun_color: vec4<f32>,            // rgb, w sky tint top blue
    ambient: vec4<f32>,
    outdoor_ambient: vec4<f32>,
    color_shift_top: vec4<f32>,      // rgb, w sky tint bottom red
    color_shift_bottom: vec4<f32>,   // rgb, w sky tint bottom green
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    atmosphere_color: vec4<f32>,
    atmosphere_decay: vec4<f32>,
    atmosphere_params: vec4<f32>,
    shadow_params: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,
    lighting_params: vec4<f32>,
    sky_params: vec4<f32>,           // sun cos radius, moon cos radius, sky tint bottom blue, specular flag
    water_params: vec4<f32>,         // wave size, wave speed, reflectance, visual clock seconds
    sky_orientation: mat3x3<f32>,
    sky_celestial: vec4<f32>,        // star count, celestial bodies, sky faces, sprite mask
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(6) var env_cube: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;
@group(0) @binding(8) var sun_texture: texture_2d<f32>;
@group(0) @binding(9) var moon_texture: texture_2d<f32>;

const PI: f32 = 3.141592653589793;
/// Star cells per sphere side. The equal-area UV square is split into
/// `STAR_GRID^2` cells, so the expected star count is `StarCount`.
const STAR_GRID: f32 = 512.0;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

// The reference stores the sky tint in the per-frame constants; rustblox
// keeps the uniform struct stable by packing it into `.w` components that no
// other pass reads. See `gpu/uniforms.rs`.
fn tint_top() -> vec3<f32> {
    return vec3<f32>(frame.sun_radiance.w, frame.moon_radiance.w, frame.sun_color.w);
}

fn tint_bottom() -> vec3<f32> {
    return vec3<f32>(frame.color_shift_top.w, frame.color_shift_bottom.w, frame.sky_params.z);
}

/// The SkyVS tint at a sky direction, in gamma space.
fn sky_tint(direction: vec3<f32>) -> vec3<f32> {
    return mix(tint_bottom(), tint_top(), clamp(direction.y, 0.0, 1.0));
}

struct BillboardBasis {
    right: vec3<f32>,
    up: vec3<f32>,
}

/// The camera-aligned tangent basis of a celestial billboard.
///
/// AdvSunVS transforms quads that the host builds facing the camera, so the
/// sprite's up axis follows the camera rather than the sky's zenith. The
/// camera's world axes come from the inverse view-projection.
fn billboard_basis(center: vec3<f32>) -> BillboardBasis {
    let inv = frame.inv_view_proj;
    let cam_right = normalize((inv * vec4<f32>(1.0, 0.0, 0.0, 0.0)).xyz);
    let cam_up = normalize((inv * vec4<f32>(0.0, 1.0, 0.0, 0.0)).xyz);
    var right = cam_right - center * dot(cam_right, center);
    if length(right) < 1.0e-4 {
        let hint = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(center.y) < 0.99);
        right = cross(hint, center);
    }
    right = normalize(right);
    var up = cam_up - center * dot(cam_up, center);
    if length(up) < 1.0e-4 {
        up = cross(center, right);
    }
    up = normalize(up);
    return BillboardBasis(right, up);
}

// The tangent-plane sprite coordinates of a celestial body's disc.
fn sprite_uv(direction: vec3<f32>, center: vec3<f32>, cos_radius: f32) -> vec2<f32> {
    let basis = billboard_basis(center);
    let tangent = sqrt(max(1.0 - cos_radius * cos_radius, 1.0e-6)) / max(cos_radius, 1.0e-4);
    return vec2<f32>(
        0.5 + 0.5 * dot(direction, basis.right) / tangent,
        0.5 - 0.5 * dot(direction, basis.up) / tangent,
    );
}

fn inside_unit(uv: vec2<f32>) -> bool {
    return uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0;
}

fn sun_sprite(direction: vec3<f32>, has_texture: bool) -> vec3<f32> {
    let center = normalize(frame.sun_direction.xyz);
    let visibility = frame.sun_direction.w * frame.sky_celestial.y;
    if visibility <= 0.0 || center.y <= -0.1045 {
        return vec3<f32>(0.0);
    }
    let cosine = dot(direction, center);
    if cosine <= frame.sky_params.x {
        return vec3<f32>(0.0);
    }
    if has_texture {
        let uv = sprite_uv(direction, center, frame.sky_params.x);
        if inside_unit(uv) {
            let sample = textureSampleLevel(sun_texture, sky_sampler, uv, 0.0);
            let decoded = sample.rgb * sample.rgb;
            let alpha = clamp(max(sample.r, max(sample.g, sample.b)), 0.0, 1.0);
            return decoded * frame.sun_color.rgb * 2.0 * alpha * visibility;
        }
    }
    let edge = smoothstep(frame.sky_params.x, frame.sky_params.x + 0.002, cosine);
    return frame.sun_color.rgb * 2.0 * edge * visibility;
}

fn moon_sprite(direction: vec3<f32>, has_texture: bool) -> vec3<f32> {
    let center = normalize(frame.moon_direction.xyz);
    let visibility = frame.moon_direction.w * frame.sky_celestial.y;
    if visibility <= 0.0 || center.y <= -0.1045 {
        return vec3<f32>(0.0);
    }
    let cosine = dot(direction, center);
    if cosine <= frame.sky_params.y {
        return vec3<f32>(0.0);
    }
    if has_texture {
        let uv = sprite_uv(direction, center, frame.sky_params.y);
        if inside_unit(uv) {
            let sample = textureSampleLevel(moon_texture, sky_sampler, uv, 0.0);
            let decoded = sample.rgb * sample.rgb;
            let alpha = clamp(max(sample.r, max(sample.g, sample.b)), 0.0, 1.0);
            return decoded * 1.4 * alpha * visibility;
        }
    }
    let edge = smoothstep(frame.sky_params.y, frame.sky_params.y + 0.002, cosine);
    return vec3<f32>(0.80, 0.82, 0.90) * 1.2 * edge * visibility;
}

// An equal-area map of the sphere: `x` is azimuth, `y` is sin(elevation).
// Every cell of the square therefore covers the same solid angle, so a
// presence threshold of `StarCount / STAR_GRID^2` yields `StarCount` stars.
fn star_coordinates(direction: vec3<f32>) -> vec2<f32> {
    let azimuth = atan2(direction.z, direction.x);
    return vec2<f32>(azimuth * (0.5 / PI) + 0.5, direction.y * 0.5 + 0.5);
}

fn star_direction(uv: vec2<f32>) -> vec3<f32> {
    let azimuth = (uv.x - 0.5) * (2.0 * PI);
    let sin_elevation = clamp(uv.y * 2.0 - 1.0, -1.0, 1.0);
    let cos_elevation = sqrt(max(1.0 - sin_elevation * sin_elevation, 0.0));
    return vec3<f32>(
        cos(azimuth) * cos_elevation,
        sin_elevation,
        sin(azimuth) * cos_elevation,
    );
}

fn star_hash(cell: vec2<f32>, salt: vec2<f32>) -> f32 {
    return hash21(cell + salt);
}

/// A deterministic star field: one candidate per equal-area cell, placed by
/// jitter and drawn as a one-pixel-radius camera-facing disc (the reference's
/// two-pixel `gl_PointSize`/billboard). `fade` follows the sun elevation and
/// `time` drives the slow twinkle carried by the reference's per-star colour.
fn star_field(direction: vec3<f32>, count: f32, fade: f32, time: f32) -> f32 {
    if fade <= 0.0 || count <= 0.0 {
        return 0.0;
    }
    let presence = clamp(count / (STAR_GRID * STAR_GRID), 0.0, 1.0);
    let uv = star_coordinates(direction) * STAR_GRID;
    let base = floor(uv);
    // A star is at most two pixels across. The angular size of one pixel
    // comes from the direction's screen-space derivative, so the sprite keeps
    // the reference's fixed pixel size at any resolution or field of view.
    let pixel_angle = max(max(length(dpdx(direction)), length(dpdy(direction))), 1.0e-6);
    let cos_radius = cos(pixel_angle);
    var brightness = 0.0;
    for (var j = -1; j <= 1; j = j + 1) {
        let row = base.y + f32(j);
        if row < 0.0 || row >= STAR_GRID {
            continue;
        }
        for (var i = -1; i <= 1; i = i + 1) {
            let unwrapped = base.x + f32(i);
            let cell = vec2<f32>(
                unwrapped - STAR_GRID * floor(unwrapped / STAR_GRID),
                row,
            );
            if star_hash(cell, vec2<f32>(17.0, 31.0)) >= presence {
                continue;
            }
            let jitter = vec2<f32>(
                star_hash(cell, vec2<f32>(3.0, 5.0)),
                star_hash(cell, vec2<f32>(7.0, 11.0)),
            );
            let star_uv = (cell + jitter) / STAR_GRID;
            let candidate = star_direction(star_uv);
            let disc = smoothstep(cos_radius, 1.0, dot(direction, candidate));
            if disc <= 0.0 {
                continue;
            }
            let magnitude = 0.35 + 0.65 * star_hash(cell, vec2<f32>(23.0, 29.0));
            let phase = star_hash(cell, vec2<f32>(41.0, 43.0)) * (2.0 * PI);
            let twinkle = 0.8 + 0.2 * sin(time * 1.7 + phase);
            brightness = max(brightness, disc * magnitude * twinkle);
        }
    }
    return brightness * fade;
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
    let sun_direction = normalize(frame.sun_direction.xyz);
    let moon_direction = normalize(frame.moon_direction.xyz);
    let sprite_mask = u32(frame.sky_celestial.w + 0.5);
    let has_faces = frame.sky_celestial.z >= 0.5;
    let rotated = normalize(frame.sky_orientation * direction);
    let tint = sky_tint(rotated);
    var color: vec3<f32>;
    if has_faces {
        let sample = textureSampleLevel(env_cube, sky_sampler, rotated, 0.0).rgb;
        // SkyVS tints the face in gamma space, then SkyFS squares it.
        let tinted = sample * tint;
        color = tinted * tinted;
    } else {
        // The procedural fallback uses the same tint and star/sprite rules.
        color = sky_gradient(rotated) * tint * tint;
        let sun_cos = max(dot(direction, sun_direction), 0.0);
        color = color
            + frame.sun_color.rgb * (0.10 * pow(sun_cos, 32.0))
                * frame.sun_direction.w * tint * tint;
    }
    if frame.sky_celestial.y >= 0.5 {
        let star_fade = clamp(-sun_direction.y / 0.1, 0.0, 1.0);
        color += vec3<f32>(0.85, 0.88, 1.0)
            * star_field(rotated, frame.sky_celestial.x, star_fade, frame.water_params.w);
        color += sun_sprite(direction, (sprite_mask & 1u) != 0u);
        color += moon_sprite(direction, (sprite_mask & 2u) != 0u);
    }
    // Atmosphere veils the horizon; the hardness of the transition follows
    // Offset, and Haze scales the veil.
    if frame.fog_params.y >= 0.5 && frame.atmosphere_params.x > 0.0 {
        let horizon = 1.0 - clamp(abs(direction.y) * 3.0, 0.0, 1.0);
        let veil = clamp(
            frame.atmosphere_params.x * horizon * (1.0 - frame.atmosphere_color.w),
            0.0,
            0.85,
        );
        color = mix(color, frame.atmosphere_color.rgb, veil);
        let sun_cos = max(dot(direction, sun_direction), 0.0);
        color += frame.sun_color.rgb * frame.atmosphere_decay.w
            * pow(sun_cos, 32.0) * 0.4;
    }
    // The reference sky pass scales the skybox by the frame exposure.
    return vec4<f32>(color * frame.camera_position.w, 1.0);
}
