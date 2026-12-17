@group(0) @binding(0) var hud_atlas: texture_2d<f32>;
@group(0) @binding(1) var hud_sampler: sampler;

struct HudVertexIn {
    @location(0) pos_ndc: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
};

struct HudVertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_hud(input: HudVertexIn) -> HudVertexOut {
    var out: HudVertexOut;
    out.clip_position = vec4<f32>(input.pos_ndc, 0.0, 1.0);
    out.color = input.color;
    out.uv = input.uv;
    return out;
}

@fragment
fn fs_hud(input: HudVertexOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(hud_atlas, hud_sampler, input.uv).r;
    let alpha = input.color.a * coverage;
    if alpha <= 0.002 {
        discard;
    }
    let linear_rgb = pow(max(input.color.rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
    return vec4<f32>(linear_rgb, alpha);
}
