struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> shadow_uniforms: ShadowUniforms;

struct ShadowVertexIn {
    @location(0) position: vec3<f32>,
};

struct ShadowInstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
};

@vertex
fn vs_shadow(input: ShadowVertexIn) -> @builtin(position) vec4<f32> {
    return shadow_uniforms.light_view_proj * vec4<f32>(input.position, 1.0);
}

@vertex
fn vs_shadow_instanced(input: ShadowVertexIn, inst: ShadowInstanceIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = model * vec4<f32>(input.position, 1.0);
    return shadow_uniforms.light_view_proj * world_pos;
}
