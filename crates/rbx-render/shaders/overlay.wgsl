// 2D overlay shader for the rustblox GPU backend.
//
// One instanced rounded rectangle per draw item. Solid fills, gradient fills,
// images, glyphs and stroke bands share the same pipeline; `clip_index.z`
// selects which of the three color sources multiply the paint. Clip regions
// are an intersection of rounded rectangles evaluated per fragment, and a
// scissor rectangle narrows each batch on the CPU.
//
// The module is prepended with shaders/common.wgsl (srgb_encode).

struct OverlayUniforms {
    target_size: vec2<f32>,
    decode_srgb: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> uniforms: OverlayUniforms;
@group(0) @binding(1) var<storage, read> clip_shapes: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> gradient_stops: array<vec4<f32>>;
@group(1) @binding(0) var source_texture: texture_2d<f32>;
@group(1) @binding(1) var source_sampler: sampler;

struct VertexIn {
    @location(0) unit: vec2<f32>,
    @location(1) center_half: vec4<f32>,
    @location(2) rot_mode: vec4<f32>,
    @location(3) uv_rect: vec4<f32>,
    @location(4) corners: vec4<f32>,
    @location(5) inner_half: vec4<f32>,
    @location(6) inner_corners: vec4<f32>,
    @location(7) color: vec4<f32>,
    @location(8) gradient: vec4<f32>,
    @location(9) gradient_frame: vec4<f32>,
    @location(10) gradient_rot_offset: vec4<f32>,
    @location(11) stop_index: vec4<u32>,
    @location(12) clip_index: vec4<u32>,
    @location(13) element: vec4<f32>,
    @location(14) element_meta: vec4<f32>,
    @location(15) element_rot: vec4<f32>,
};

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) world: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) shape0: vec4<f32>,
    @location(5) @interpolate(flat) shape1: vec4<f32>,
    @location(6) @interpolate(flat) inner_corners: vec4<f32>,
    @location(7) @interpolate(flat) gradient: vec4<f32>,
    @location(8) @interpolate(flat) gradient_frame: vec4<f32>,
    @location(9) @interpolate(flat) gradient_rot: f32,
    @location(10) @interpolate(flat) gradient_offset: vec2<f32>,
    @location(11) @interpolate(flat) stop_index: vec4<u32>,
    @location(12) @interpolate(flat) clip_index: vec4<u32>,
    @location(13) @interpolate(flat) element: vec4<f32>,
    @location(14) @interpolate(flat) element_meta: vec4<f32>,
    @location(15) @interpolate(flat) element_rot: vec4<f32>,
};

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    var output: VertexOut;
    let half = input.center_half.zw;
    let centered = (input.unit - vec2<f32>(0.5, 0.5)) * 2.0 * half;
    let radians = input.rot_mode.x;
    let c = cos(radians);
    let s = sin(radians);
    let rotated = vec2<f32>(
        centered.x * c - centered.y * s,
        centered.x * s + centered.y * c,
    );
    let world = input.center_half.xy + rotated;
    let clip = vec2<f32>(
        world.x / uniforms.target_size.x * 2.0 - 1.0,
        1.0 - world.y / uniforms.target_size.y * 2.0,
    );
    output.position = vec4<f32>(clip, 0.0, 1.0);
    output.local = input.unit * 2.0 * half;
    output.world = world;
    output.uv = mix(input.uv_rect.xy, input.uv_rect.zw, input.unit);
    output.color = input.color;
    output.shape0 = vec4<f32>(half.x, half.y, input.corners.x, input.corners.y);
    output.shape1 = vec4<f32>(
        input.corners.z,
        input.corners.w,
        input.inner_half.x,
        input.inner_half.y,
    );
    output.inner_corners = input.inner_corners;
    output.gradient = input.gradient;
    output.gradient_frame = input.gradient_frame;
    output.gradient_rot = input.gradient_rot_offset.x;
    output.gradient_offset = input.gradient_rot_offset.yz;
    output.stop_index = input.stop_index;
    output.clip_index = input.clip_index;
    output.element = input.element;
    output.element_meta = input.element_meta;
    output.element_rot = input.element_rot;
    return output;
}

// Rotates (point - pivot) by -radians. Layer space has Y pointing down, so a
// positive GUI rotation is clockwise.
fn inverse_rotate(point: vec2<f32>, pivot: vec2<f32>, radians: f32) -> vec2<f32> {
    let delta = point - pivot;
    let c = cos(radians);
    let s = sin(radians);
    return vec2<f32>(delta.x * c + delta.y * s, -delta.x * s + delta.y * c);
}

// Signed distance to a rounded box centred on the origin. `radii` is
// (top-left, top-right, bottom-right, bottom-left).
fn sd_round_rect(point: vec2<f32>, half: vec2<f32>, radii: vec4<f32>) -> f32 {
    var radius = radii.x;
    if (point.x > 0.0) {
        radius = select(radii.y, radii.z, point.y > 0.0);
    } else {
        radius = select(radii.x, radii.w, point.y > 0.0);
    }
    let q = abs(point) - half + vec2<f32>(radius, radius);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// One-pixel analytic coverage for a layer-space distance.
fn coverage(distance: f32) -> f32 {
    return clamp(0.5 - distance, 0.0, 1.0);
}

fn sample_ramp(parameter: f32, base: u32, count: u32) -> vec4<f32> {
    if (count == 0u) {
        return vec4<f32>(1.0, 1.0, 1.0, 1.0);
    }
    var previous = gradient_stops[base];
    if (parameter <= previous.w) {
        return previous;
    }
    var index = 1u;
    loop {
        if (index >= count) {
            break;
        }
        let next = gradient_stops[base + index];
        if (parameter <= next.w) {
            let span = next.w - previous.w;
            let fraction = select(0.0, (parameter - previous.w) / span, span > 0.0);
            return mix(previous, next, fraction);
        }
        previous = next;
        index = index + 1u;
    }
    return gradient_stops[base + count - 1u];
}

fn gradient_parameter(input: VertexOut) -> f32 {
    let frame = input.gradient_frame;
    let local = inverse_rotate(input.world, frame.xy, input.gradient_rot);
    let size = frame.zw;
    let delta = local - size * 0.5;
    let offset = input.gradient_offset;
    let kind = input.gradient.x;
    let theta = input.gradient.y;
    let scale = max(input.gradient.z, 0.001);
    var parameter = 0.5;
    if (kind < 0.5) {
        let direction = vec2<f32>(cos(theta), sin(theta));
        let span = abs(size.x * cos(theta)) + abs(size.y * sin(theta));
        if (span > 0.0) {
            parameter = 0.5 + dot(delta - offset, direction) / (scale * span);
        }
    } else if (kind < 1.5) {
        let denominator = scale * (size.x + size.y) * 0.25;
        if (denominator > 0.0) {
            parameter = length(delta - offset) / denominator;
        } else {
            parameter = 0.0;
        }
    } else if (kind < 2.5) {
        let half = size * 0.5;
        if (half.x > 0.0 && half.y > 0.0) {
            let normalised = vec2<f32>(
                (delta.x - offset.x) / half.x,
                (delta.y - offset.y) / half.y,
            );
            let c = cos(theta);
            let s = sin(theta);
            let rotated = vec2<f32>(
                normalised.x * c + normalised.y * s,
                -normalised.x * s + normalised.y * c,
            );
            parameter = length(rotated) / scale;
        } else {
            parameter = 0.0;
        }
    } else {
        if (length(delta) > 0.0) {
            var angle = degrees(atan2(delta.y, delta.x)) - degrees(theta);
            angle = angle - 360.0 * floor(angle / 360.0);
            let sweep = clamp(scale * 360.0, 0.001, 360.0);
            parameter = clamp(angle / sweep, 0.0, 1.0);
        } else {
            parameter = 0.0;
        }
    }
    let tile = input.gradient.w;
    if (tile < 0.5) {
        return clamp(parameter, 0.0, 1.0);
    }
    if (tile < 1.5) {
        return parameter - floor(parameter);
    }
    let wrapped = parameter - 2.0 * floor(parameter * 0.5);
    return select(2.0 - wrapped, wrapped, wrapped <= 1.0);
}

fn sample_gradient(input: VertexOut) -> vec4<f32> {
    let parameter = gradient_parameter(input);
    let color = sample_ramp(parameter, input.stop_index.x, input.stop_index.y);
    let transparency = sample_ramp(parameter, input.stop_index.z, input.stop_index.w).x;
    let alpha = clamp(1.0 - transparency, 0.0, 1.0);
    return vec4<f32>(
        clamp(color.rgb, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)) * alpha,
        alpha,
    );
}

fn clip_coverage(world: vec2<f32>, base: u32, count: u32) -> f32 {
    var mask = 1.0;
    for (var index = 0u; index < count; index = index + 1u) {
        let slot = base + index * 3u;
        let rect = clip_shapes[slot];
        let clip_meta = clip_shapes[slot + 1u];
        let tail = clip_shapes[slot + 2u];
        let local = inverse_rotate(world, rect.xy, clip_meta.x) + rect.zw;
        let radii = vec4<f32>(clip_meta.y, clip_meta.z, clip_meta.w, tail.x);
        mask = mask * coverage(sd_round_rect(local - rect.zw, rect.zw, radii));
    }
    return mask;
}

fn element_coverage(input: VertexOut) -> f32 {
    let local = inverse_rotate(input.world, input.element.xy, input.element_rot.x) + input.element.zw;
    return coverage(sd_round_rect(local - input.element.zw, input.element.zw, input.element_meta));
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    let half = input.shape0.xy;
    let radii = vec4<f32>(input.shape0.z, input.shape0.w, input.shape1.x, input.shape1.y);
    let local = input.local;
    let outer_distance = sd_round_rect(local - half, half, radii);
    var alpha = coverage(outer_distance);
    let flags = input.clip_index.z;
    let inner_half = input.shape1.zw;
    let inner_local = local - (half - inner_half);
    let inner_distance = sd_round_rect(inner_local - inner_half, inner_half, input.inner_corners);
    if ((flags & 4u) != 0u) {
        alpha = alpha * (1.0 - coverage(inner_distance));
    }
    var color = input.color;
    if ((flags & 1u) != 0u) {
        let sampled = textureSampleLevel(source_texture, source_sampler, input.uv, 0.0);
        color = color * vec4<f32>(sampled.rgb * sampled.a, sampled.a);
    } else if ((flags & 8u) != 0u) {
        let sampled = textureSampleLevel(source_texture, source_sampler, input.uv, 0.0).a;
        color = color * sampled;
    }
    if ((flags & 2u) != 0u) {
        color = color * sample_gradient(input);
    }
    if ((flags & 16u) != 0u) {
        alpha = alpha * element_coverage(input);
    }
    if (input.clip_index.y > 0u) {
        alpha = alpha * clip_coverage(input.world, input.clip_index.x, input.clip_index.y);
    }
    // GUI colours are display-referred sRGB fractions. The encoded
    // `Rgba8Unorm` display target takes them unchanged; an sRGB host target
    // decodes and re-encodes in hardware, so the shader converts them to
    // linear before blending.
    var output = color * alpha;
    if (uniforms.decode_srgb > 0.5) {
        output = vec4<f32>(
            srgb_decode(output.r),
            srgb_decode(output.g),
            srgb_decode(output.b),
            output.a,
        );
    }
    return output;
}
