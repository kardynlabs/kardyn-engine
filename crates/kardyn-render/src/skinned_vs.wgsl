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
    let skin =
        joint_mats[base + input.joints.x] * input.weights.x +
        joint_mats[base + input.joints.y] * input.weights.y +
        joint_mats[base + input.joints.z] * input.weights.z +
        joint_mats[base + input.joints.w] * input.weights.w;
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let m = model * skin;
    let world_pos = (m * vec4<f32>(input.position, 1.0)).xyz;
    let c0 = m[0].xyz;
    let c1 = m[1].xyz;
    let c2 = m[2].xyz;
    let det_sign = select(1.0, -1.0, dot(c0, cross(c1, c2)) < 0.0);
    let normal_mat = mat3x3<f32>(cross(c1, c2), cross(c2, c0), cross(c0, c1));
    let world_n_raw = (normal_mat * input.normal) * det_sign;
    let world_n = select(vec3<f32>(0.0, 1.0, 0.0), normalize(world_n_raw), dot(world_n_raw, world_n_raw) > 1e-8);
    let world_t_raw = mat3x3<f32>(c0, c1, c2) * input.tangent.xyz;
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
