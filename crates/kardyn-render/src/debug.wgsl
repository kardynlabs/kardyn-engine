struct PointLight {
    pos_range: vec4<f32>,
    color_intensity: vec4<f32>,
    spot_dir_cos: vec4<f32>,
};

struct Uniforms {
    view_proj: mat4x4<f32>,
    light_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    mode_flags: vec4<f32>,
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    sky_top_col: vec4<f32>,
    sky_horizon_col: vec4<f32>,
    point_lights: array<PointLight, 8>,
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

struct DebugIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct DebugOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_debug(input: DebugIn) -> DebugOut {
    var out: DebugOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.color = input.color;
    return out;
}

@fragment
fn fs_debug(input: DebugOut) -> @location(0) vec4<f32> {
    let linear_rgb = pow(max(input.color.rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
    return vec4<f32>(linear_rgb, input.color.a);
}
