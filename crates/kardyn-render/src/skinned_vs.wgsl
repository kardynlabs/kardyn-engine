@group(2) @binding(0)
var<storage, read> joint_mats: array<mat4x4<f32>>;

struct SkinnedVertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
};

struct SkinnedInstanceIn {
    @location(8) model_0: vec4<f32>,
    @location(9) model_1: vec4<f32>,
    @location(10) model_2: vec4<f32>,
    @location(11) model_3: vec4<f32>,
    @location(12) tint: vec4<f32>,
    @location(13) joint_offset: u32,
};

@vertex
fn vs_main_skinned(input: SkinnedVertexIn, inst: SkinnedInstanceIn) -> VertexOut {
    let base = inst.joint_offset;
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    // Use the exact same skin_position path as vs_depth_skinned / vs_depth_mask_skinned
    // so depth-prepass and color-pass clip_position match bit-for-bit under Equal compare.
    let sp = skin_position(base, input.position, input.joints, input.weights);
    let world_pos = (model * sp).xyz;
    var skin = joint_mats[base + input.joints.x] * input.weights.x;
    if (input.weights.y != 0.0) {
        skin += joint_mats[base + input.joints.y] * input.weights.y;
    }
    if (input.weights.z != 0.0) {
        skin += joint_mats[base + input.joints.z] * input.weights.z;
    }
    if (input.weights.w != 0.0) {
        skin += joint_mats[base + input.joints.w] * input.weights.w;
    }
    let m3 = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)
        * mat3x3<f32>(skin[0].xyz, skin[1].xyz, skin[2].xyz);
    let c0 = m3[0];
    let c1 = m3[1];
    let c2 = m3[2];
    let det_sign = select(1.0, -1.0, dot(c0, cross(c1, c2)) < 0.0);
    let normal_mat = mat3x3<f32>(cross(c1, c2), cross(c2, c0), cross(c0, c1));
    let world_n_raw = (normal_mat * input.normal) * det_sign;
    let world_n = select(vec3<f32>(0.0, 1.0, 0.0), normalize(world_n_raw), dot(world_n_raw, world_n_raw) > 1e-8);
    let world_t_raw = m3 * input.tangent.xyz;
    let world_t = select(vec3<f32>(1.0, 0.0, 0.0), normalize(world_t_raw), dot(world_t_raw, world_t_raw) > 1e-8);

    var out: VertexOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_n;
    out.uv = input.uv;
    out.color = input.color * inst.tint;
    out.material = input.material;
    out.world_tangent = vec4<f32>(world_t, input.tangent.w * det_sign);
    return out;
}

struct SkinnedDepthIn {
    @location(0) position: vec3<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
};

fn skin_position(base: u32, position: vec3<f32>, joints: vec4<u32>, weights: vec4<f32>) -> vec4<f32> {
    let p = vec4<f32>(position, 1.0);
    var sp = (joint_mats[base + joints.x] * p) * weights.x;
    if (weights.y != 0.0) {
        sp += (joint_mats[base + joints.y] * p) * weights.y;
    }
    if (weights.z != 0.0) {
        sp += (joint_mats[base + joints.z] * p) * weights.z;
    }
    if (weights.w != 0.0) {
        sp += (joint_mats[base + joints.w] * p) * weights.w;
    }
    return sp;
}

@vertex
fn vs_depth_skinned(input: SkinnedDepthIn, inst: SkinnedInstanceIn) -> DepthPosOut {
    let sp = skin_position(inst.joint_offset, input.position, input.joints, input.weights);
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * sp).xyz;
    var out: DepthPosOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    return out;
}

@vertex
fn vs_depth_mask_skinned(input: SkinnedVertexIn, inst: SkinnedInstanceIn) -> DepthMaskOut {
    let sp = skin_position(inst.joint_offset, input.position, input.joints, input.weights);
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * sp).xyz;
    var out: DepthMaskOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    out.uv = input.uv;
    out.alpha = input.color.a * inst.tint.a;
    return out;
}

@vertex
fn vs_depth_capture_skinned(input: SkinnedVertexIn, inst: SkinnedInstanceIn) -> DepthCaptureMaskOut {
    let base = inst.joint_offset;
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let sp = skin_position(base, input.position, input.joints, input.weights);
    let world_pos = (model * sp).xyz;
    var skin = joint_mats[base + input.joints.x] * input.weights.x;
    if (input.weights.y != 0.0) {
        skin += joint_mats[base + input.joints.y] * input.weights.y;
    }
    if (input.weights.z != 0.0) {
        skin += joint_mats[base + input.joints.z] * input.weights.z;
    }
    if (input.weights.w != 0.0) {
        skin += joint_mats[base + input.joints.w] * input.weights.w;
    }
    let m3 = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)
        * mat3x3<f32>(skin[0].xyz, skin[1].xyz, skin[2].xyz);
    let c0 = m3[0];
    let c1 = m3[1];
    let c2 = m3[2];
    let det_sign = select(1.0, -1.0, dot(c0, cross(c1, c2)) < 0.0);
    let normal_mat = mat3x3<f32>(cross(c1, c2), cross(c2, c0), cross(c0, c1));
    let world_n_raw = (normal_mat * input.normal) * det_sign;
    let world_n = select(vec3<f32>(0.0, 1.0, 0.0), normalize(world_n_raw), dot(world_n_raw, world_n_raw) > 1e-8);
    var out: DepthCaptureMaskOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_n;
    out.uv = input.uv;
    out.alpha = input.color.a * inst.tint.a;
    return out;
}
