// Procedural sky background for the scene pass.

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
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;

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
    let color = procedural_sky(
        direction,
        normalize(frame.sun_direction.xyz),
        normalize(frame.moon_direction.xyz),
        frame.sun_color.rgb,
        frame.sun_direction.w,
        frame.moon_direction.w,
        frame.sky_params.x,
        frame.sky_params.y,
    );
    // The reference sky pass scales the skybox by the frame exposure.
    return vec4<f32>(color * frame.camera_position.w, 1.0);
}
