struct SsaoUniforms {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    params: vec4<f32>, // x: full_width, y: full_height, z: radius, w: world depth minimum
};

@group(0) @binding(0)
var depth_msaa: texture_depth_multisampled_2d;
@group(0) @binding(1)
var<uniform> ssao_u: SsaoUniforms;

struct FullscreenOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_ssao(@builtin(vertex_index) idx: u32) -> FullscreenOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: FullscreenOut;
    out.pos = vec4<f32>(positions[idx], 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

fn load_view_pos(uv: vec2<f32>) -> vec3<f32> {
    let dims = vec2<i32>(i32(ssao_u.params.x), i32(ssao_u.params.y));
    let px = clamp(vec2<i32>(uv * ssao_u.params.xy), vec2<i32>(0), dims - vec2<i32>(1));
    let d = textureLoad(depth_msaa, px, 0);
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let vp = ssao_u.inv_proj * ndc;
    return vp.xyz / max(abs(vp.w), 0.00001) * sign(vp.w);
}

fn load_depth(uv: vec2<f32>) -> f32 {
    let dims = vec2<i32>(i32(ssao_u.params.x), i32(ssao_u.params.y));
    let px = clamp(vec2<i32>(uv * ssao_u.params.xy), vec2<i32>(0), dims - vec2<i32>(1));
    return textureLoad(depth_msaa, px, 0);
}

@fragment
fn fs_ssao(input: FullscreenOut) -> @location(0) vec4<f32> {
    let d_center = load_depth(input.uv);
    if (d_center >= 0.9995 || d_center < ssao_u.params.w) {
        return vec4<f32>(1.0, 1.0, 1.0, 1.0);
    }

    let inv_res = vec2<f32>(1.0 / max(ssao_u.params.x, 1.0), 1.0 / max(ssao_u.params.y, 1.0));
    let p_c = load_view_pos(input.uv);
    let p_r = load_view_pos(input.uv + vec2<f32>(inv_res.x * 2.0, 0.0));
    let p_u = load_view_pos(input.uv + vec2<f32>(0.0, inv_res.y * 2.0));
    let raw_n = cross(p_r - p_c, p_u - p_c);
    let n = select(vec3<f32>(0.0, 0.0, 1.0), normalize(raw_n), dot(raw_n, raw_n) > 1e-10);
    // Ensure view-space normal faces the camera (origin in view space).
    let view_n = select(n, -n, dot(n, -p_c) < 0.0);

    // Build deterministic per-pixel rotated tangent basis (no random texture required).
    let px_f = floor(input.uv * ssao_u.params.xy);
    let hash = fract(sin(dot(px_f, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let angle = hash * 6.2831853;
    let rand_vec = normalize(vec3<f32>(cos(angle), sin(angle), 0.0));
    let tangent = normalize(rand_vec - view_n * dot(rand_vec, view_n));
    let bitangent = cross(view_n, tangent);
    let tbn = mat3x3<f32>(tangent, bitangent, view_n);

    var kernel = array<vec3<f32>, 12>(
        vec3<f32>( 0.14,  0.08, 0.18),
        vec3<f32>(-0.22,  0.15, 0.24),
        vec3<f32>( 0.12, -0.28, 0.22),
        vec3<f32>(-0.35, -0.18, 0.30),
        vec3<f32>( 0.42,  0.22, 0.35),
        vec3<f32>(-0.16,  0.48, 0.32),
        vec3<f32>( 0.30, -0.45, 0.40),
        vec3<f32>(-0.55,  0.12, 0.45),
        vec3<f32>( 0.18,  0.62, 0.48),
        vec3<f32>(-0.48, -0.48, 0.52),
        vec3<f32>( 0.66, -0.18, 0.56),
        vec3<f32>(-0.25,  0.72, 0.62),
    );

    let radius = ssao_u.params.z;
    let bias = 0.035;
    var occlusion: f32 = 0.0;

    for (var i: u32 = 0u; i < 12u; i = i + 1u) {
        let sample_pos = p_c + (tbn * kernel[i]) * radius;
        let offset = ssao_u.proj * vec4<f32>(sample_pos, 1.0);
        if (offset.w > 0.0001) {
            let s_ndc = offset.xyz / offset.w;
            let s_uv = vec2<f32>(s_ndc.x * 0.5 + 0.5, 0.5 - s_ndc.y * 0.5);
            if (s_uv.x >= 0.0 && s_uv.x <= 1.0 && s_uv.y >= 0.0 && s_uv.y <= 1.0) {
                let sample_view = load_view_pos(s_uv);
                let range_check = smoothstep(0.0, 1.0, radius / max(abs(p_c.z - sample_view.z), 0.001));
                // Right-handed view space: closer surfaces have larger (less negative) z.
                let occluded = select(0.0, 1.0, sample_view.z >= sample_pos.z + bias);
                occlusion += occluded * range_check;
            }
        }
    }

    let ao = clamp(1.0 - (occlusion / 12.0), 0.15, 1.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}
