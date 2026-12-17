struct PointLight {
    pos_range: vec4<f32>,
    color_intensity: vec4<f32>,
    spot_dir_cos: vec4<f32>,
};

struct Uniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    light_view_proj_near: mat4x4<f32>,
    light_view_proj_far: mat4x4<f32>,
    spot_view_proj: mat4x4<f32>,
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
@group(0) @binding(3)
var env_tex: texture_2d<f32>;
@group(0) @binding(4)
var env_sampler: sampler;

struct SkyOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

const PI: f32 = 3.14159265359;

@vertex
fn vs_sky(@builtin(vertex_index) idx: u32) -> SkyOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: SkyOut;
    out.pos = vec4<f32>(p, 0.99999, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_sky(input: SkyOut) -> @location(0) vec4<f32> {
    let far_clip = uniforms.inv_view_proj * vec4<f32>(input.ndc, 1.0, 1.0);
    let world_far = far_clip.xyz / max(abs(far_clip.w), 0.0001) * sign(far_clip.w);
    let dir = normalize(world_far - uniforms.camera_pos.xyz);
    let u = atan2(dir.z, dir.x) / (2.0 * PI) + 0.5;
    let v = acos(clamp(dir.y, -1.0, 1.0)) / PI;
    let col = textureSampleLevel(env_tex, env_sampler, vec2<f32>(u, v), 0.0).rgb;
    return vec4<f32>(col, 1.0);
}
