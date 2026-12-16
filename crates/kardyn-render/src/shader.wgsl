struct Uniforms {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,
    mode_flags: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.world_normal = input.normal;
    out.color = input.color;
    return out;
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    if (uniforms.mode_flags.x < 0.5) {
        return input.color;
    }

    let n = normalize(input.world_normal);
    let l = normalize(uniforms.light_dir.xyz);
    let ndotl = max(dot(n, l), 0.0);

    let hemi = n.y * 0.5 + 0.5;
    let ambient = mix(vec3<f32>(0.18, 0.20, 0.24), vec3<f32>(0.42, 0.45, 0.52), hemi);
    let fill = max(dot(n, normalize(vec3<f32>(-0.6, 0.3, -0.5))), 0.0) * 0.22;
    let lit = input.color.rgb * (ambient + vec3<f32>(0.85, 0.82, 0.78) * ndotl + vec3<f32>(0.55, 0.65, 0.80) * fill);
    return vec4<f32>(min(lit, vec3<f32>(1.0)), input.color.a);
}
