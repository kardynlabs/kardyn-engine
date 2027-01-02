struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> shadow_u: ShadowUniforms;

@group(1) @binding(0)
var<storage, read> joint_mats: array<mat4x4<f32>>;

struct SkinnedShadowIn {
    @location(0) position: vec3<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
};

struct SkinnedShadowInstanceIn {
    @location(8) model_0: vec4<f32>,
    @location(9) model_1: vec4<f32>,
    @location(10) model_2: vec4<f32>,
    @location(11) model_3: vec4<f32>,
    @location(13) joint_offset: u32,
};

@vertex
fn vs_shadow_skinned(input: SkinnedShadowIn, inst: SkinnedShadowInstanceIn) -> @builtin(position) vec4<f32> {
    let base = inst.joint_offset;
    let p = vec4<f32>(input.position, 1.0);
    var sp = (joint_mats[base + input.joints.x] * p) * input.weights.x;
    if (input.weights.y != 0.0) {
        sp += (joint_mats[base + input.joints.y] * p) * input.weights.y;
    }
    if (input.weights.z != 0.0) {
        sp += (joint_mats[base + input.joints.z] * p) * input.weights.z;
    }
    if (input.weights.w != 0.0) {
        sp += (joint_mats[base + input.joints.w] * p) * input.weights.w;
    }
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = model * sp;
    return shadow_u.light_view_proj * world_pos;
}
