struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> shadow_uniforms: ShadowUniforms;

struct ShadowVertexIn {
    @location(0) position: vec3<f32>,
};

@vertex
fn vs_shadow(input: ShadowVertexIn) -> @builtin(position) vec4<f32> {
    return shadow_uniforms.light_view_proj * vec4<f32>(input.position, 1.0);
}
