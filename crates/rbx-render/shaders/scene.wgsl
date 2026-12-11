// Mesh pass: opaque, transparent and additive surfaces.
//
// The shading model is the canonical rustblox choice in
// docs/spec/rendering.md section 3.10: Lambert diffuse, GGX/Smith/Schlick
// specular, the sun and moon, the capped local-light list, ambient terms,
// reflectance, then fog or atmosphere. Tangent-space normal maps, the
// roughness/metalness/emissive maps of a SurfaceAppearance and the partial
// transmittance of the sun shadow map are applied here.

struct LocalLight {
    position: vec4<f32>,   // xyz emitter position, w range in studs
    axis: vec4<f32>,       // xyz emission axis, w full cone angle in degrees
    color: vec4<f32>,      // rgb radiance (colour times brightness), w kind
    corner: vec4<f32>,     // surface light: xyz world face corner, w sample count
    u_axis: vec4<f32>,     // surface light: xyz world +u, w face width
    v_axis: vec4<f32>,     // surface light: xyz world +v, w face height
    padding: vec4<f32>,
};

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,      // xyz, w unused
    sun_direction: vec4<f32>,        // xyz, w visibility
    moon_direction: vec4<f32>,       // xyz, w visibility
    sun_radiance: vec4<f32>,         // rgb
    moon_radiance: vec4<f32>,        // rgb
    sun_color: vec4<f32>,            // rgb
    ambient: vec4<f32>,              // rgb, w ambient-occlusion intensity
    outdoor_ambient: vec4<f32>,      // rgb, w global-shadows flag
    color_shift_top: vec4<f32>,      // rgb
    color_shift_bottom: vec4<f32>,   // rgb
    fog_color: vec4<f32>,            // rgb, w fog start
    fog_params: vec4<f32>,           // fog end, atmosphere present, atmosphere start, density
    atmosphere_color: vec4<f32>,     // rgb, w offset
    atmosphere_decay: vec4<f32>,     // rgb, w glare
    atmosphere_params: vec4<f32>,    // haze, environment diffuse scale, environment specular scale, specular flag
    shadow_params: vec4<f32>,        // filter radius texels, shadow enabled, texel size, normal bias
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,          // x local light count
    lighting_params: vec4<f32>,      // attenuation mode, brightness, technology, unused
    sky_params: vec4<f32>,           // sun cos radius, moon cos radius, star fade, specular flag
    water_params: vec4<f32>,         // wave size, wave speed per minute, reflectance, time
};

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,       // rgb, w opacity
    material: vec4<f32>,     // roughness, metalness, reflectance, reflection response
    emission: vec4<f32>,     // rgb, w unlit flag
    emissive: vec4<f32>,     // SurfaceAppearance emissive tint rgb, w strength
    flags: vec4<u32>,        // double sided, additive, map mask, alpha mode
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
@group(0) @binding(4) var shadow_transmittance: texture_2d<f32>;
@group(0) @binding(5) var shadow_transmittance_sampler: sampler;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;
@group(2) @binding(0) var albedo_texture: texture_2d<f32>;
@group(2) @binding(1) var albedo_sampler: sampler;
@group(2) @binding(2) var normal_texture: texture_2d<f32>;
@group(2) @binding(3) var roughness_texture: texture_2d<f32>;
@group(2) @binding(4) var metalness_texture: texture_2d<f32>;
@group(2) @binding(5) var emissive_texture: texture_2d<f32>;
@group(2) @binding(6) var surface_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_tangent: vec3<f32>,
    @location(4) tangent_handedness: f32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let world = draw.model * vec4<f32>(input.position, 1.0);
    var output: VertexOutput;
    output.clip_position = frame.view_proj * world;
    output.world_position = world.xyz;
    output.world_normal = normalize(draw.normal_matrix * input.normal);
    output.uv = input.uv;
    output.world_tangent = normalize(draw.normal_matrix * input.tangent.xyz);
    output.tangent_handedness = select(-1.0, 1.0, input.tangent.w >= 0.0);
    return output;
}

fn falloff(mode: u32, range: f32, distance: f32) -> f32 {
    let r = clamp(range, 0.0, 120.0);
    if r <= 0.0 {
        return 0.0;
    }
    if distance >= r {
        return 0.0;
    }
    let ratio = distance / r;
    if mode == 0u {
        let value = 1.0 - ratio * ratio;
        return clamp(value * value, 0.0, 1.0);
    }
    if distance <= 0.0 {
        return 1.0;
    }
    let value = 1.0 - ratio * ratio * ratio * ratio;
    return clamp(value * value / max(distance * distance, 1.0), 0.0, 1.0);
}

fn spot_cone(angle_degrees: f32, cos_theta: f32) -> f32 {
    let angle = max(clamp(angle_degrees, 0.0, 180.0), 1.0);
    let alpha = radians(angle * 0.5);
    let beta = max(alpha - radians(5.0), 0.0);
    let cos_alpha = cos(alpha);
    let cos_beta = cos(beta);
    let denominator = cos_beta - cos_alpha;
    if denominator <= 1.0e-6 {
        return select(0.0, 1.0, cos_theta >= cos_alpha);
    }
    let t = clamp((cos_theta - cos_alpha) / denominator, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn surface_sample(light: LocalLight, point: vec3<f32>, mode: u32, u: f32, v: f32) -> f32 {
    let origin = light.corner.xyz
        + light.u_axis.xyz * (light.u_axis.w * u)
        + light.v_axis.xyz * (light.v_axis.w * v);
    let normal = -cross(light.u_axis.xyz, light.v_axis.xyz);
    let offset = point - origin;
    let distance = length(offset);
    let direction = select(normal, offset / max(distance, 1.0e-6), distance > 1.0e-6);
    let cos_theta = dot(direction, normal);
    return falloff(mode, light.position.w, distance) * spot_cone(light.axis.w, cos_theta);
}

fn local_light_direction(light: LocalLight, point: vec3<f32>) -> vec3<f32> {
    let kind = u32(light.color.w + 0.5);
    if kind == 2u {
        let offset = point - light.corner.xyz;
        let u = clamp(dot(offset, light.u_axis.xyz), 0.0, light.u_axis.w);
        let v = clamp(dot(offset, light.v_axis.xyz), 0.0, light.v_axis.w);
        let closest = light.corner.xyz + light.u_axis.xyz * u + light.v_axis.xyz * v;
        return normalize(point - closest + vec3<f32>(0.0, 0.0, 1.0e-6));
    }
    return normalize(point - light.position.xyz + vec3<f32>(0.0, 0.0, 1.0e-6));
}

fn local_light_radiance(light: LocalLight, point: vec3<f32>, mode: u32) -> f32 {
    let kind = u32(light.color.w + 0.5);
    if kind == 2u {
        let use_grid = light.corner.w >= 9.0;
        if use_grid {
            var total = 0.0;
            for (var i = 0u; i < 3u; i = i + 1u) {
                for (var j = 0u; j < 3u; j = j + 1u) {
                    total = total + surface_sample(
                        light,
                        point,
                        mode,
                        0.25 + 0.25 * f32(i),
                        0.25 + 0.25 * f32(j),
                    );
                }
            }
            return total / 9.0;
        }
        return surface_sample(light, point, mode, 0.5, 0.5);
    }
    let axis = normalize(light.axis.xyz);
    let offset = point - light.position.xyz;
    let distance = length(offset);
    let direction = select(axis, offset / max(distance, 1.0e-6), distance > 1.0e-6);
    let fall = falloff(mode, light.position.w, distance);
    if kind == 0u {
        return fall;
    }
    return fall * spot_cone(light.axis.w, dot(direction, axis));
}

fn shadow_factor(world_position: vec3<f32>, normal: vec3<f32>) -> f32 {
    if frame.shadow_params.y < 0.5 {
        return 1.0;
    }
    let biased = world_position + normal * frame.shadow_params.w;
    let clip = frame.light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return 1.0;
    }
    let radius = max(frame.shadow_params.x, 1.0) * frame.shadow_params.z;
    let reference = ndc.z - 0.0015;
    var taps = array<vec2<f32>, 12>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.326, -0.406),
        vec2<f32>(-0.840, -0.074),
        vec2<f32>(-0.696, 0.457),
        vec2<f32>(0.969, 0.143),
        vec2<f32>(-0.282, -0.688),
        vec2<f32>(0.165, 0.833),
        vec2<f32>(0.517, -0.746),
        vec2<f32>(-0.932, -0.364),
        vec2<f32>(-0.582, 0.752),
        vec2<f32>(0.584, 0.614),
        vec2<f32>(-0.063, -0.207),
    );
    var lit = 0.0;
    for (var i = 0u; i < 12u; i = i + 1u) {
        let sample_uv = uv + taps[i] * radius;
        let stored = textureSampleLevel(shadow_map, shadow_sampler, sample_uv, 0);
        // A partially transparent caster stores its transmittance in the
        // shadow colour target, so a shaded sample keeps that fraction of the
        // sun instead of turning fully black.
        let transmitted = textureSampleLevel(
            shadow_transmittance,
            shadow_transmittance_sampler,
            sample_uv,
            0,
        ).r;
        lit = lit + select(transmitted, 1.0, stored >= reference);
    }
    return lit / 12.0;
}

fn distribution_ggx(roughness: f32, n_dot_h: f32) -> f32 {
    let alpha = roughness * roughness;
    let alpha_squared = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (alpha_squared - 1.0) + 1.0;
    return alpha_squared / (3.14159265 * denominator * denominator);
}

fn geometry_smith(roughness: f32, n_dot_l: f32, n_dot_v: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let g_l = n_dot_l / (n_dot_l * (1.0 - k) + k);
    let g_v = n_dot_v / (n_dot_v * (1.0 - k) + k);
    return g_l * g_v;
}

fn specular_brdf(
    normal: vec3<f32>,
    view: vec3<f32>,
    light: vec3<f32>,
    albedo: vec3<f32>,
    roughness: f32,
    metalness: f32,
    n_dot_l: f32,
    n_dot_v: f32,
) -> vec3<f32> {
    let h = normalize(view + light);
    let n_dot_h = max(dot(normal, h), 0.0);
    let v_dot_h = max(dot(view, h), 0.0);
    let f0 = mix(vec3<f32>(0.04, 0.04, 0.04), albedo, metalness);
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - v_dot_h, 5.0);
    let d = distribution_ggx(roughness, n_dot_h);
    let g = geometry_smith(roughness, n_dot_l, n_dot_v);
    return d * g * fresnel / (4.0 * n_dot_v * n_dot_l + 1.0e-4);
}

fn ambient_irradiance(normal: vec3<f32>) -> vec3<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    let shift = frame.lighting_params.y
        * (frame.color_shift_top.rgb * max(normal.y, 0.0)
            + frame.color_shift_bottom.rgb * max(-normal.y, 0.0))
        * 0.25;
    if technology == 0 || technology == 2 {
        return frame.ambient.rgb + shift;
    }
    let base = select(
        max(frame.outdoor_ambient.rgb, frame.ambient.rgb),
        frame.ambient.rgb,
        frame.outdoor_ambient.w < 0.5,
    );
    return base * frame.ambient.w + shift;
}

@fragment
fn fs_main(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    let unlit = draw.emission.w >= 0.5;
    let additive = draw.flags.y != 0u;
    let map_mask = draw.flags.z;
    let has_surface = (map_mask & 16u) != 0u;
    let alpha_mode = draw.flags.w;
    let face = select(-1.0, 1.0, front_facing);
    var n = normalize(input.world_normal) * face;
    if has_surface && (map_mask & 1u) != 0u {
        let tangent_sample = textureSample(normal_texture, surface_sampler, input.uv).rgb * 2.0 - 1.0;
        var tangent = input.world_tangent - n * dot(n, input.world_tangent);
        if dot(tangent, tangent) < 1.0e-10 {
            tangent = select(
                vec3<f32>(1.0, 0.0, 0.0),
                vec3<f32>(0.0, 1.0, 0.0),
                abs(n.x) > 0.9,
            );
        }
        tangent = normalize(tangent);
        let bitangent = normalize(cross(n, tangent)) * input.tangent_handedness;
        n = normalize(
            tangent * tangent_sample.x + bitangent * tangent_sample.y + n * tangent_sample.z
        );
    }
    let v = normalize(frame.camera_position.xyz - input.world_position);
    let sampled = textureSample(albedo_texture, albedo_sampler, input.uv);
    var albedo = draw.albedo.rgb * sampled.rgb;
    var surface_alpha = 1.0;
    if has_surface {
        // SurfaceAppearance.AlphaMode:
        // 0 Overlay ignores alpha, 1 Transparency uses it (with an alpha test
        // on the opaque path), 2 TintMask scales the tint, 3 Opaque ignores it.
        if alpha_mode == 2u {
            albedo = albedo * sampled.a;
        } else if alpha_mode == 1u {
            if draw.albedo.w > 0.98 {
                if sampled.a < 0.5 {
                    discard;
                }
            } else {
                surface_alpha = sampled.a;
            }
        }
    } else {
        surface_alpha = sampled.a;
    }
    let opacity = draw.albedo.w * surface_alpha;
    var roughness = draw.material.x;
    var metalness = draw.material.y;
    if has_surface && (map_mask & 2u) != 0u {
        roughness = textureSample(roughness_texture, surface_sampler, input.uv).g;
    }
    if has_surface && (map_mask & 4u) != 0u {
        metalness = textureSample(metalness_texture, surface_sampler, input.uv).b;
    }
    roughness = clamp(roughness, 0.02, 1.0);
    metalness = clamp(metalness, 0.0, 1.0);
    let n_dot_v = max(dot(n, v), 1.0e-4);
    var emission = draw.emission.rgb;
    if has_surface && (map_mask & 8u) != 0u {
        let mask = textureSample(emissive_texture, surface_sampler, input.uv).r;
        emission = emission + draw.emissive.rgb * mask * draw.emissive.w;
    }
    var shaded = emission;
    if additive {
        shaded = draw.emission.rgb;
    } else if !unlit {
        var diffuse_energy = vec3<f32>(0.0);
        var specular_energy = vec3<f32>(0.0);
        let sun_shadow = shadow_factor(input.world_position, n);
        let sun_direction = normalize(frame.sun_direction.xyz);
        let sun_n_dot_l = dot(n, sun_direction);
        if technology == 0 || technology == 2 {
            let wrapped = max(0.0, (sun_n_dot_l + 0.2) / 1.2);
            diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * wrapped * sun_shadow;
        } else {
            let n_dot_l = max(sun_n_dot_l, 0.0);
            diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * n_dot_l * sun_shadow;
            if frame.sky_params.w >= 0.5 {
                specular_energy = specular_energy
                    + specular_brdf(n, v, sun_direction, albedo, roughness, metalness, n_dot_l, n_dot_v)
                        * frame.sun_radiance.rgb * n_dot_l * sun_shadow;
            }
        }
        let moon_direction = normalize(frame.moon_direction.xyz);
        let moon_n_dot_l = max(dot(n, moon_direction), 0.0);
        diffuse_energy = diffuse_energy + frame.moon_radiance.rgb * moon_n_dot_l;
        if frame.sky_params.w >= 0.5 {
            specular_energy = specular_energy
                + specular_brdf(n, v, moon_direction, albedo, roughness, metalness, moon_n_dot_l, n_dot_v)
                    * frame.moon_radiance.rgb * moon_n_dot_l;
        }
        let mode = u32(frame.lighting_params.x + 0.5);
        let count = min(frame.light_count.x, 32u);
        for (var i = 0u; i < count; i = i + 1u) {
            let light = lights[i];
            let radiance = local_light_radiance(light, input.world_position, mode);
            if radiance <= 0.0 {
                continue;
            }
            let direction = local_light_direction(light, input.world_position);
            let n_dot_l = max(dot(n, direction), 0.0);
            if n_dot_l <= 0.0 {
                continue;
            }
            diffuse_energy = diffuse_energy + light.color.rgb * radiance * n_dot_l;
            let local_specular = technology == 4 || technology == 5;
            if local_specular && frame.sky_params.w >= 0.5 {
                specular_energy = specular_energy
                    + specular_brdf(n, v, direction, albedo, roughness, metalness, n_dot_l, n_dot_v)
                        * light.color.rgb * radiance * n_dot_l;
            }
        }
        let diffuse = albedo * ((1.0 - metalness) / 3.14159265) * diffuse_energy;
        let ambient = albedo * (1.0 - metalness) * ambient_irradiance(n);
        shaded = diffuse + specular_energy + ambient + emission;
        if frame.sky_params.w >= 0.5 {
            let reflected = reflect(-v, n);
            let env = procedural_sky(
                reflected,
                sun_direction,
                moon_direction,
                frame.sun_color.rgb,
                frame.sun_direction.w,
                frame.moon_direction.w,
                frame.sky_params.x,
                frame.sky_params.y,
            );
            let f0 = mix(vec3<f32>(0.04), albedo, metalness);
            let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - n_dot_v, 5.0);
            shaded = shaded + env * frame.atmosphere_params.z * fresnel;
            let reflectance = clamp(draw.material.z * draw.material.w, 0.0, 1.0);
            shaded = mix(shaded, env, reflectance);
        }
    }
    let distance = length(input.world_position - frame.camera_position.xyz);
    if frame.fog_params.y >= 0.5 {
        let x = max(0.0, distance - frame.fog_params.z);
        let tau = frame.fog_params.w * x / 1000.0;
        let scatter = clamp((1.0 - exp(-tau)) * (1.0 - frame.atmosphere_color.w), 0.0, 1.0);
        let to_fragment = normalize(input.world_position - frame.camera_position.xyz);
        let cos_sun = dot(to_fragment, normalize(frame.sun_direction.xyz));
        let away = 0.5 * (1.0 - max(cos_sun, 0.0));
        let decay_mix = away * clamp(frame.atmosphere_params.x + frame.atmosphere_decay.w, 0.0, 1.0);
        var tint = mix(frame.atmosphere_color.rgb, frame.atmosphere_decay.rgb, decay_mix);
        let haze = 1.0 - exp(-frame.atmosphere_params.x * x / 1000.0);
        tint = mix(tint, frame.atmosphere_color.rgb, haze);
        let glare = frame.atmosphere_decay.w * pow(max(cos_sun, 0.0), 8.0) * scatter;
        shaded = mix(shaded, tint, scatter) + frame.sun_color.rgb * glare * 0.25;
    } else {
        let fog = clamp(
            (distance - frame.fog_color.w) / max(frame.fog_params.x - frame.fog_color.w, 1.0e-6),
            0.0,
            1.0,
        );
        shaded = mix(shaded, frame.fog_color.rgb, fog);
    }
    return vec4<f32>(shaded * opacity, opacity);
}
