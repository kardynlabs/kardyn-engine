struct PointLight {
    pos_range: vec4<f32>,       // xyz: world pos, w: max range
    color_intensity: vec4<f32>, // rgb: color, w: intensity
    spot_dir_cos: vec4<f32>,    // xyz: unit spotlight dir, w: cos(outer_cone) or -2.0 for point light
};

struct Decal {
    center_radius: vec4<f32>,
    normal_depth: vec4<f32>,
    color: vec4<f32>,
};

struct Uniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    light_view_proj_near: mat4x4<f32>,
    light_view_proj_far: mat4x4<f32>,
    spot_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    environment: vec4<f32>,    // xy: diffuse and specular IBL scales, z: yaw in turns, w: probe fade
    light_dir: vec4<f32>,       // xyz: unit vector toward light, w: intensity
    light_color: vec4<f32>,     // rgb: color, w: shadows_enabled (1.0 / 0.0)
    mode_flags: vec4<f32>,      // x: 1.0 = 3D PBR, y: active point light count, z: spot_shadow_idx (<0 = none), w: ibl_intensity
    fog_color: vec4<f32>,       // rgb: linear fog color, w: fog_enabled (1.0 / 0.0)
    fog_params: vec4<f32>,      // x: fog_start, y: fog_end, z: hdr_mode (1.0 skips inline tonemap), w: csm_near_split
    probe_center: vec4<f32>,    // xyz: world-space capture origin, w: environment active
    probe_extent: vec4<f32>,    // xyz: world-space box half extents, w: decal count
    point_lights: array<PointLight, 64>,
    decals: array<Decal, 16>,
    cluster_scale: vec4<f32>,
    mirror_center: vec4<f32>,   // w: capture (-1), disabled (0), or surface strength
    mirror_extent: vec4<f32>,   // xyz: receiver half extents, w: ripple
    mirror_clock: vec4<f32>,    // x: elapsed_secs, y: water, zw: inv main render dimensions
};

struct MaterialUniforms {
    emissive_and_normal_scale: vec4<f32>, // xyz: emissive RGB, w: normal_scale (0.0 disables normal map)
    alpha_params: vec4<f32>,              // x: alpha_cutoff, y: alpha_mode (0=opaque, 1=mask, 2=blend), z: two-sided, w: camera space
    pbr_factors: vec4<f32>,               // x: metallic_scale, y: roughness_scale, z: has_normal_tex, w: has_mr_tex
    tex_flags: vec4<f32>,                 // x: has_albedo_tex, y: has_emissive_tex, z/w: reserved
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;
@group(0) @binding(1)
var shadow_map: texture_depth_2d_array;
@group(0) @binding(2)
var shadow_sampler: sampler_comparison;
@group(0) @binding(3)
var env_tex: texture_2d<f32>;
@group(0) @binding(4)
var env_sampler: sampler;
@group(0) @binding(5) var mirror_tex: texture_2d<f32>;
@group(0) @binding(6) var<storage, read> light_clusters: array<vec2<u32>>;

@group(1) @binding(0)
var albedo_tex: texture_2d<f32>;
@group(1) @binding(1)
var albedo_sampler: sampler;
@group(1) @binding(2)
var normal_tex: texture_2d<f32>;
@group(1) @binding(3)
var mr_tex: texture_2d<f32>;
@group(1) @binding(4)
var pbr_sampler: sampler;
@group(1) @binding(5)
var<uniform> material_u: MaterialUniforms;

@group(1) @binding(6) var emissive_tex: texture_2d<f32>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec2<f32>, // [metallic, roughness] (roughness < 0.01 = unlit glowing particle)
    @location(5) tangent: vec4<f32>,  // [tx, ty, tz, handedness]
};

struct VertexOut {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec2<f32>,
    @location(5) world_tangent: vec4<f32>,
};

struct FragmentIn {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec2<f32>,
    @location(5) world_tangent: vec4<f32>,
};

struct InstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
    @location(10) tint: vec4<f32>,
};

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.world_pos = input.position;
    out.world_normal = input.normal;
    out.uv = input.uv;
    out.color = input.color;
    out.material = input.material;
    out.world_tangent = input.tangent;
    return out;
}

@vertex
fn vs_main_instanced(input: VertexIn, inst: InstanceIn) -> VertexOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * vec4<f32>(input.position, 1.0)).xyz;
    let c0 = inst.model_0.xyz;
    let c1 = inst.model_1.xyz;
    let c2 = inst.model_2.xyz;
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

const PI: f32 = 3.14159265359;
const FILL_L: vec3<f32> = vec3<f32>(-0.70606308, 0.38018781, -0.59743799);

fn sample_shadow_ndc_pcf(ndc: vec3<f32>, layer: i32, bias: f32) -> f32 {
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z;

    if (uv.x < 0.001 || uv.x > 0.999 || uv.y < 0.001 || uv.y > 0.999 || depth <= 0.0 || depth >= 1.0) {
        return 1.0;
    }

    let z = depth - bias;
    // Planar reflection capture uses a single hardware-filtered comparison tap.
    if (uniforms.mirror_center.w < 0.0) {
        return textureSampleCompareLevel(shadow_map, shadow_sampler, uv, layer, z);
    }

    // Each linear comparison averages four neighboring depths. A rotated
    // four-point pattern gives a soft kernel without a dynamic tap loop.
    let inv_size = uniforms.cluster_scale.z;
    let step = vec2<f32>(select(1.0, 1.25, layer == 1) * inv_size);
    let a = vec2<f32>(0.55, 1.24) * step;
    let b = vec2<f32>(1.24, -0.55) * step;
    return 0.25 * (textureSampleCompareLevel(shadow_map, shadow_sampler, uv+a, layer, z)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, uv-a, layer, z)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, uv+b, layer, z)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, uv-b, layer, z));
}

fn sample_shadow_layer_pcf(
    light_vp: mat4x4<f32>,
    layer: i32,
    offset_pos: vec3<f32>,
    bias: f32,
) -> f32 {
    let light_clip = light_vp * vec4<f32>(offset_pos, 1.0);
    if (light_clip.w <= 0.0001) {
        return 1.0;
    }
    return sample_shadow_ndc_pcf(light_clip.xyz / light_clip.w, layer, bias);
}

fn sample_csm_shadow(
    world_pos: vec3<f32>,
    world_normal: vec3<f32>,
    l: vec3<f32>,
    cam_dist: f32,
) -> f32 {
    if (uniforms.light_color.w < 0.5) {
        return 1.0;
    }
    let ndotl = max(dot(world_normal, l), 0.0);
    let split_dist = uniforms.fog_params.w;

    if (uniforms.mirror_center.w < 0.0) {
        if (cam_dist < split_dist) {
            let offset_near = world_pos + world_normal * (0.022 + 0.028 * (1.0 - ndotl));
            let near_ndc = (uniforms.light_view_proj_near * vec4<f32>(offset_near, 1.0)).xyz;
            let near_edge = max(abs(near_ndc.x), abs(near_ndc.y));
            if (near_edge < 0.95) {
                return sample_shadow_ndc_pcf(near_ndc, 0, 0.0008);
            }
        }
        let offset_far = world_pos + world_normal * (0.055 + 0.06 * (1.0 - ndotl));
        let far_ndc = (uniforms.light_view_proj_far * vec4<f32>(offset_far, 1.0)).xyz;
        return sample_shadow_ndc_pcf(far_ndc, 1, 0.0014);
    }

    if (cam_dist < split_dist) {
        let offset_near = world_pos + world_normal * (0.022 + 0.028 * (1.0 - ndotl));
        // Directional cascades use orthographic projections (clip.w == 1.0).
        let near_ndc = (uniforms.light_view_proj_near * vec4<f32>(offset_near, 1.0)).xyz;
        let near_edge = max(abs(near_ndc.x), abs(near_ndc.y));
        if (near_edge < 0.85 && cam_dist < split_dist * 0.85) {
            return sample_shadow_ndc_pcf(near_ndc, 0, 0.0008);
        }
        let offset_far = world_pos + world_normal * (0.055 + 0.06 * (1.0 - ndotl));
        let far_ndc = (uniforms.light_view_proj_far * vec4<f32>(offset_far, 1.0)).xyz;
        let s_far = sample_shadow_ndc_pcf(far_ndc, 1, 0.0014);
        if (near_edge < 0.98) {
            let s_near = sample_shadow_ndc_pcf(near_ndc, 0, 0.0008);
            let blend_edge = smoothstep(0.85, 0.98, near_edge);
            let blend_dist = smoothstep(split_dist * 0.85, split_dist, cam_dist);
            return mix(s_near, s_far, max(blend_edge, blend_dist));
        }
        return s_far;
    }

    let offset_far = world_pos + world_normal * (0.055 + 0.06 * (1.0 - ndotl));
    let far_ndc = (uniforms.light_view_proj_far * vec4<f32>(offset_far, 1.0)).xyz;
    return sample_shadow_ndc_pcf(far_ndc, 1, 0.0014);
}

fn equirect_uv_unit(d: vec3<f32>) -> vec2<f32> {
    let u = atan2(d.z, d.x) / (2.0 * PI) + 0.5 - uniforms.environment.z;
    let v = acos(clamp(d.y, -1.0, 1.0)) / PI;
    return vec2<f32>(u, v);
}

fn equirect_uv(dir: vec3<f32>) -> vec2<f32> {
    return equirect_uv_unit(normalize(dir));
}

// Intersect the reflected ray with the nearest exit plane of a local box.
// Sampling from the capture origin gives surfaces inside the box parallax.
fn reflected_radiance(world: vec3<f32>, ray: vec3<f32>, roughness: f32) -> vec3<f32> {
    let level = roughness * 4.0;
    let distant = textureSampleLevel(env_tex, env_sampler, equirect_uv_unit(ray), level).rgb;
    let extent = uniforms.probe_extent.xyz;
    let local = world - uniforms.probe_center.xyz;
    if (any(abs(local) >= extent)) {
        return distant;
    }
    let travel = (extent - sign(ray) * local) / max(abs(ray), vec3<f32>(1e-8));
    let wall = local + ray * min(travel.x, min(travel.y, travel.z));
    let projected = textureSampleLevel(env_tex, env_sampler, equirect_uv(wall), level).rgb;
    // Broad reflection lobes have little directional parallax.
    var weight = 1.0 - roughness * roughness;
    if (uniforms.environment.w > 0.0) {
        let relative = abs(local) / extent;
        let edge = 1.0 - max(relative.x, max(relative.y, relative.z));
        weight *= smoothstep(0.0, uniforms.environment.w, edge);
    }
    return mix(distant, projected, weight);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let x = clamp(1.0 - cos_theta, 0.0, 1.0);
    let x2 = x * x;
    return f0 + (vec3<f32>(1.0) - f0) * (x2 * x2 * x);
}

fn cook_torrance_brdf_precomp(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    ndotl: f32,
    f0: vec3<f32>,
    ndotv: f32,
    a2: f32,
    k_g: f32,
    g_v: f32,
    diff_base: vec3<f32>,
) -> vec3<f32> {
    let h = normalize(v + l);
    let ndoth = max(dot(n, h), 0.0);
    let hdotv = max(dot(h, v), 0.0);
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let d0 = PI * denom * denom + 0.0001;
    let d1 = ndotl * (1.0 - k_g) + k_g + 0.0001;
    let d2 = 4.0 * ndotv * ndotl + 0.001;
    let f = fresnel_schlick(hdotv, f0);
    let spec = (a2 * g_v * ndotl / (d0 * d1 * d2)) * f;
    let diffuse = (vec3<f32>(1.0) - f) * diff_base;
    return (diffuse + spec) * ndotl;
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn eval_main_fragment(input: FragmentIn, is_front: bool) -> vec4<f32> {
    var tex_sample = vec4<f32>(1.0);
    if (material_u.tex_flags.x > 0.5) {
        if (uniforms.mode_flags.x > 0.5) {
            tex_sample = textureSample(albedo_tex, pbr_sampler, input.uv);
        } else {
            tex_sample = textureSample(albedo_tex, albedo_sampler, input.uv);
        }
    }
    let base_color = tex_sample * input.color;
    let alpha_mode = material_u.alpha_params.y;
    let alpha_cutoff = material_u.alpha_params.x;

    // Mask mode enforces configured alpha cutoff; opaque/2D discards near-zero sprite transparency.
    if (alpha_mode > 0.5 && alpha_mode < 1.5) {
        if (base_color.a < alpha_cutoff) {
            discard;
        }
    } else if (base_color.a < 0.02) {
        discard;
    }

    if (uniforms.mode_flags.x < 0.5) {
        return base_color;
    }

    // Self-lit 3D glowing particle billboard path (roughness < 0.01 cannot occur on validated PBR materials).
    if (input.material.y < 0.01) {
        let centered = (input.uv - vec2<f32>(0.5, 0.5)) * 2.0;
        let radial = select(1.0 - dot(centered, centered), 1.0 - centered.x * centered.x, input.material.x < -0.5);
        if (radial <= 0.0) {
            discard;
        }
        let glow = radial * radial;
        let raw_glow = base_color.rgb * (1.2 + glow * 1.4);
        let out_rgb = select(aces_tonemap(raw_glow), raw_glow, uniforms.fog_params.z > 0.5);
        return vec4<f32>(out_rgb, base_color.a * glow);
    }

    return shade_surface(input, is_front, base_color);
}

fn capture_clipped(world_pos: vec3<f32>, world_normal: vec3<f32>) -> bool {
    let local = world_pos - uniforms.mirror_center.xyz;
    // The Y tolerance identifies displaced receiver surfaces. It must not
    // raise the clipping plane across the entire reflected scene.
    if (local.y <= 0.0 || material_u.alpha_params.w > 0.0) {
        return true;
    }
    if (all(abs(local) <= uniforms.mirror_extent.xyz)) {
        if (world_normal.y * world_normal.y > 0.5625 * dot(world_normal, world_normal)) {
            return true;
        }
    }
    return false;
}

@fragment
fn fs_main(input: FragmentIn, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    return eval_main_fragment(input, is_front);
}

// Opaque glTF and instanced primitive sections can use early depth testing, with no discard or blending.
@fragment
fn fs_solid(input: FragmentIn, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    var tex_sample = vec4<f32>(1.0);
    if (material_u.tex_flags.x > 0.5) {
        tex_sample = textureSample(albedo_tex, pbr_sampler, input.uv);
    }
    return shade_surface(input, is_front, tex_sample * input.color);
}

// Planar reflection capture entry points clip below the plane and on the receiver surface
// before issuing material texture fetches.
@fragment
fn fs_capture_main(input: FragmentIn, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    if (capture_clipped(input.world_pos, input.world_normal)) {
        discard;
    }
    return eval_main_fragment(input, is_front);
}

@fragment
fn fs_capture_solid(input: FragmentIn, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    if (capture_clipped(input.world_pos, input.world_normal)) {
        discard;
    }
    var tex_sample = vec4<f32>(1.0);
    if (material_u.tex_flags.x > 0.5) {
        tex_sample = textureSample(albedo_tex, pbr_sampler, input.uv);
    }
    return shade_surface(input, is_front, tex_sample * input.color);
}

struct DepthPosIn {
    @location(0) position: vec3<f32>,
};

struct DepthPosOut {
    @invariant @builtin(position) clip_position: vec4<f32>,
};

struct DepthInstIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
};

@vertex
fn vs_depth_instanced(input: DepthPosIn, inst: DepthInstIn) -> DepthPosOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * vec4<f32>(input.position, 1.0)).xyz;
    var out: DepthPosOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    return out;
}

struct DepthMaskIn {
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) alpha: f32,
};

struct DepthMaskOut {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

struct DepthMaskFragIn {
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

@vertex
fn vs_depth_mask_instanced(input: DepthMaskIn, inst: InstanceIn) -> DepthMaskOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * vec4<f32>(input.position, 1.0)).xyz;
    var out: DepthMaskOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    out.uv = input.uv;
    out.alpha = input.alpha * inst.tint.a;
    return out;
}

@fragment
fn fs_depth_mask(input: DepthMaskFragIn) {
    var tex_a = 1.0;
    if (material_u.tex_flags.x > 0.5) {
        tex_a = textureSample(albedo_tex, pbr_sampler, input.uv).a;
    }
    let a = tex_a * input.alpha;
    let alpha_mode = material_u.alpha_params.y;
    let alpha_cutoff = material_u.alpha_params.x;
    if (alpha_mode > 0.5 && alpha_mode < 1.5) {
        if (a < alpha_cutoff) {
            discard;
        }
    } else if (a < 0.02) {
        discard;
    }
}

struct DepthDynOut {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) material: vec2<f32>,
};

struct DepthDynFragIn {
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) material: vec2<f32>,
};

@vertex
fn vs_depth_main(input: VertexIn) -> DepthDynOut {
    var out: DepthDynOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.uv = input.uv;
    out.alpha = input.color.a;
    out.material = input.material;
    return out;
}

@fragment
fn fs_depth_main(input: DepthDynFragIn) {
    var tex_a = 1.0;
    if (material_u.tex_flags.x > 0.5) {
        tex_a = textureSample(albedo_tex, pbr_sampler, input.uv).a;
    }
    let a = tex_a * input.alpha;
    let alpha_mode = material_u.alpha_params.y;
    let alpha_cutoff = material_u.alpha_params.x;
    if (alpha_mode > 0.5 && alpha_mode < 1.5) {
        if (a < alpha_cutoff) {
            discard;
        }
    } else if (a < 0.02) {
        discard;
    }
    if (input.material.y < 0.01) {
        let centered = (input.uv - vec2<f32>(0.5, 0.5)) * 2.0;
        let radial = select(1.0 - dot(centered, centered), 1.0 - centered.x * centered.x, input.material.x < -0.5);
        if (radial <= 0.0) {
            discard;
        }
    }
}

struct DepthCaptureSolidOut {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
};

struct DepthCaptureSolidFragIn {
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
};

@vertex
fn vs_depth_capture_instanced(input: VertexIn, inst: InstanceIn) -> DepthCaptureSolidOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * vec4<f32>(input.position, 1.0)).xyz;
    let c0 = inst.model_0.xyz;
    let c1 = inst.model_1.xyz;
    let c2 = inst.model_2.xyz;
    let det_sign = select(1.0, -1.0, dot(c0, cross(c1, c2)) < 0.0);
    let normal_mat = mat3x3<f32>(cross(c1, c2), cross(c2, c0), cross(c0, c1));
    let world_n_raw = (normal_mat * input.normal) * det_sign;
    let world_n = select(vec3<f32>(0.0, 1.0, 0.0), normalize(world_n_raw), dot(world_n_raw, world_n_raw) > 1e-8);
    var out: DepthCaptureSolidOut;
    out.clip_position = uniforms.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_n;
    return out;
}

@fragment
fn fs_depth_capture_solid(input: DepthCaptureSolidFragIn) {
    if (capture_clipped(input.world_pos, input.world_normal)) {
        discard;
    }
}

struct DepthCaptureMaskOut {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) alpha: f32,
};

struct DepthCaptureMaskFragIn {
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) alpha: f32,
};

@vertex
fn vs_depth_capture_mask_instanced(input: VertexIn, inst: InstanceIn) -> DepthCaptureMaskOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * vec4<f32>(input.position, 1.0)).xyz;
    let c0 = inst.model_0.xyz;
    let c1 = inst.model_1.xyz;
    let c2 = inst.model_2.xyz;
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

@fragment
fn fs_depth_capture_mask(input: DepthCaptureMaskFragIn) {
    if (capture_clipped(input.world_pos, input.world_normal)) {
        discard;
    }
    var tex_a = 1.0;
    if (material_u.tex_flags.x > 0.5) {
        tex_a = textureSample(albedo_tex, pbr_sampler, input.uv).a;
    }
    let a = tex_a * input.alpha;
    let alpha_mode = material_u.alpha_params.y;
    let alpha_cutoff = material_u.alpha_params.x;
    if (alpha_mode > 0.5 && alpha_mode < 1.5) {
        if (a < alpha_cutoff) {
            discard;
        }
    } else if (a < 0.02) {
        discard;
    }
}

@fragment
fn fs_depth_capture_main(input: FragmentIn) {
    if (capture_clipped(input.world_pos, input.world_normal)) {
        discard;
    }
    var tex_a = 1.0;
    if (material_u.tex_flags.x > 0.5) {
        tex_a = textureSample(albedo_tex, pbr_sampler, input.uv).a;
    }
    let a = tex_a * input.color.a;
    let alpha_mode = material_u.alpha_params.y;
    let alpha_cutoff = material_u.alpha_params.x;
    if (alpha_mode > 0.5 && alpha_mode < 1.5) {
        if (a < alpha_cutoff) {
            discard;
        }
    } else if (a < 0.02) {
        discard;
    }
    if (input.material.y < 0.01) {
        let centered = (input.uv - vec2<f32>(0.5, 0.5)) * 2.0;
        let radial = select(1.0 - dot(centered, centered), 1.0 - centered.x * centered.x, input.material.x < -0.5);
        if (radial <= 0.0) {
            discard;
        }
    }
}

fn shade_surface(input: FragmentIn, is_front: bool, base_color: vec4<f32>) -> vec4<f32> {
    let alpha_mode = material_u.alpha_params.y;
    let ns = material_u.emissive_and_normal_scale.w;
    var map_n_sample = vec3<f32>(0.5, 0.5, 1.0);
    if (ns > 0.0 && material_u.pbr_factors.z > 0.5) {
        map_n_sample = textureSample(normal_tex, pbr_sampler, input.uv).xyz;
    }
    var mr_sample = vec4<f32>(1.0);
    if (material_u.pbr_factors.w > 0.5) {
        mr_sample = textureSample(mr_tex, pbr_sampler, input.uv);
    }

    let is_double_sided = material_u.alpha_params.z > 0.5;
    let face_sign = select(1.0, select(-1.0, 1.0, is_front), is_double_sided);
    let geom_n = normalize(input.world_normal) * face_sign;
    var n = geom_n;

    if (ns > 0.0 && material_u.pbr_factors.z > 0.5) {
        let raw_t = input.world_tangent.xyz;
        let ortho_t = raw_t - geom_n * dot(geom_n, raw_t);
        let t_len = length(ortho_t);
        if (t_len > 0.0001) {
            let t = ortho_t / t_len;
            let b = cross(geom_n, t) * (input.world_tangent.w * face_sign);
            let map_n_raw = map_n_sample * 2.0 - vec3<f32>(1.0);
            let map_n = normalize(vec3<f32>(map_n_raw.xy * ns, max(map_n_raw.z, 0.001)));
            n = normalize(t * map_n.x + b * map_n.y + geom_n * map_n.z);
        }
    }

    let to_cam = uniforms.camera_pos.xyz - input.world_pos;
    let cam_dist = length(to_cam);
    let v = to_cam / max(cam_dist, 1e-8);
    let l = uniforms.light_dir.xyz;

    var albedo = base_color.rgb;
    if (material_u.alpha_params.w == 0.0 && alpha_mode < 1.5 && uniforms.probe_extent.w > 0.5) {
        for (var i = 0u; i < u32(uniforms.probe_extent.w); i++) {
            let mark = uniforms.decals[i];
            let delta = input.world_pos - mark.center_radius.xyz;
            let bounds = vec2<f32>(mark.center_radius.w, mark.normal_depth.w);
            if (dot(delta, delta) > dot(bounds, bounds)) { continue; }
            let axis = mark.normal_depth.xyz;
            let z = dot(delta, axis);
            if (abs(z) > mark.normal_depth.w || dot(axis, geom_n) < 0.45) { continue; }
            let radial = delta - z * axis;
            let r2 = dot(radial, radial) / (mark.center_radius.w * mark.center_radius.w);
            let coverage = 1.0 - smoothstep(0.48, 1.0, r2);
            albedo = mix(albedo, mark.color.rgb, coverage * mark.color.a);
        }
    }
    let metallic = clamp(input.material.x * material_u.pbr_factors.x * mr_sample.b, 0.0, 1.0);
    let roughness = clamp(input.material.y * material_u.pbr_factors.y * mr_sample.g, 0.04, 1.0);
    let ndotv = max(dot(n, v), 0.001);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    let a = roughness * roughness;
    let a2 = a * a;
    let r_g = roughness + 1.0;
    let k_g = (r_g * r_g) * 0.125;
    let g_v = ndotv / (ndotv * (1.0 - k_g) + k_g + 0.0001);
    let diff_base = (1.0 - metallic) * albedo * (1.0 / PI);

    var direct = vec3<f32>(0.0);
    let ndotl_sun = dot(n, l);
    if (ndotl_sun > 0.0 && uniforms.light_dir.w > 0.0) {
        let shadow = sample_csm_shadow(input.world_pos, geom_n, l, cam_dist);
        if (shadow > 0.0) {
            let radiance = uniforms.light_color.rgb * uniforms.light_dir.w;
            direct = cook_torrance_brdf_precomp(n, v, l, ndotl_sun, f0, ndotv, a2, k_g, g_v, diff_base) * radiance * shadow;
        }
    }

    if (uniforms.mode_flags.y > 0.5) {
        // Fragment position.w is reciprocal eye depth. Each cluster cell stores a 64-bit light mask.
        let tile = min(vec2<u32>(input.clip_position.xy * uniforms.cluster_scale.xy), vec2<u32>(31u, 15u));
        let slice = u32(clamp(3.0 - 3.0 * log2(input.clip_position.w), 0.0, 23.0));
        let cell = (slice * 16u + tile.y) * 32u + tile.x;
        let mask = light_clusters[cell];
        let has_spot_shadow = uniforms.mode_flags.z >= -0.5;
        let spot_shadow_idx = i32(floor(uniforms.mode_flags.z + 0.5));
        // FXC cannot write through a dynamically indexed vector component.
        var low = mask.x;
        var high = mask.y;
        while ((low | high) != 0u) {
            var i: u32;
            if (low != 0u) {
                i = firstTrailingBit(low);
                low &= low - 1u;
            } else {
                i = 32u + firstTrailingBit(high);
                high &= high - 1u;
            }
            let pl = uniforms.point_lights[i];
            let to_light = pl.pos_range.xyz - input.world_pos;
            let dist_sq = dot(to_light, to_light);
            let range = pl.pos_range.w;
            let n_dot_raw = dot(n, to_light);
            if (dist_sq < range * range && dist_sq > 1e-8 && n_dot_raw > 0.0) {
                let inv_dist = inverseSqrt(dist_sq);
                let dist = dist_sq * inv_dist;
                let pl_dir = to_light * inv_dist;
                let falloff = clamp(1.0 - dist * pl.color_intensity.w, 0.0, 1.0);
                var atten = (falloff * falloff) / (1.0 + dist_sq * 0.22);
                if (pl.spot_dir_cos.w > -1.5) {
                    let spot_cos = dot(-pl_dir, pl.spot_dir_cos.xyz);
                    let outer_cos = pl.spot_dir_cos.w;
                    let inner_cos = mix(outer_cos, 1.0, 0.28);
                    atten *= smoothstep(outer_cos, inner_cos, spot_cos);
                }
                if (atten > 0.0001) {
                    var spot_shadow: f32 = 1.0;
                    if (has_spot_shadow && i32(i) == spot_shadow_idx) {
                        let spot_offset = input.world_pos + geom_n * 0.035;
                        spot_shadow = sample_shadow_layer_pcf(uniforms.spot_view_proj, 2, spot_offset, 0.0012);
                    }
                    if (spot_shadow > 0.0) {
                        let pl_rad = pl.color_intensity.rgb * (atten * spot_shadow);
                        let ndotl_pl = n_dot_raw * inv_dist;
                        direct += cook_torrance_brdf_precomp(n, v, pl_dir, ndotl_pl, f0, ndotv, a2, k_g, g_v, diff_base) * pl_rad;
                    }
                }
            }
        }
    }

    // Prefiltered equirectangular IBL irradiance + roughness-mip specular reflections, modulated by ORM occlusion (R).
    let ao = clamp(mr_sample.r, 0.0, 1.0);
    let ibl_scale = uniforms.mode_flags.w;

    var ambient = vec3<f32>(0.0);
    var env_spec = vec3<f32>(0.0);
    if (ibl_scale > 0.0) {
        let refl = reflect(-v, n);
        let hemi_up = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
        if (uniforms.probe_center.w > 0.5) {
            if (uniforms.environment.x > 0.0) {
                let diff_env = textureSampleLevel(env_tex, env_sampler, equirect_uv_unit(n), 4.0).rgb;
                // Grounded hemisphere ambient attenuation so shadowed undersides & ground contacts read with natural depth.
                let hemi_grounding = mix(0.68, 1.06, hemi_up);
                let floor_amb = mix(vec3<f32>(0.05, 0.06, 0.07), vec3<f32>(0.10, 0.12, 0.16), hemi_up);
                ambient = max(diff_env * 0.85 * hemi_grounding, floor_amb) * albedo * (1.0 - metallic * 0.5) * ao * ibl_scale * uniforms.environment.x;
            }
            if (uniforms.environment.y > 0.0) {
                let spec_env = reflected_radiance(input.world_pos, refl, roughness);
                let spec_weight = mix(0.25, 1.05, 1.0 - roughness);
                env_spec = fresnel_schlick(ndotv, f0) * spec_env * spec_weight * ao * ibl_scale * uniforms.environment.y;
            }
        } else {
            let default_ground = vec3<f32>(0.15, 0.17, 0.22);
            let default_zenith = vec3<f32>(0.42, 0.48, 0.58);
            let hemi_color = mix(default_ground, default_zenith, hemi_up);
            ambient = hemi_color * albedo * (1.0 - metallic * 0.45) * ao * ibl_scale * uniforms.environment.x;
            let refl_t = clamp(refl.y * 0.5 + 0.5, 0.0, 1.0);
            let env_tint = mix(default_ground * 1.1, default_zenith * 1.35, refl_t);
            env_spec = fresnel_schlick(ndotv, f0) * env_tint * (1.0 - roughness) * 0.65 * ao * ibl_scale * uniforms.environment.y;
        }
    }

    let fill_ndotl = max(dot(n, FILL_L), 0.0);
    let fill = diff_base * vec3<f32>(0.30, 0.38, 0.52) * fill_ndotl;

    var emissive = material_u.emissive_and_normal_scale.xyz;
    if (material_u.tex_flags.y > 0.5 && any(emissive > vec3<f32>(0.0))) {
        emissive *= textureSampleLevel(emissive_tex, pbr_sampler, input.uv, 0.0).rgb;
    }
    var linear_color = ambient + env_spec + direct + fill + emissive;
    var fog_transmission = 1.0;
    if (uniforms.fog_color.w > 0.5) {
        let fog_range = max(uniforms.fog_params.y - uniforms.fog_params.x, 0.001);
        let fog_t = clamp((cam_dist - uniforms.fog_params.x) / fog_range, 0.0, 1.0);
        let sun_dot = max(dot(-v, l), 0.0);
        let sun_d2 = sun_dot * sun_dot;
        let sun_scatter = sun_d2 * sun_d2 * sun_d2;
        let aerial_fog = mix(uniforms.fog_color.rgb, uniforms.light_color.rgb * 1.05, sun_scatter * 0.32);
        let fog_t2 = fog_t * fog_t;
        linear_color = mix(linear_color, aerial_fog, fog_t2);
        fog_transmission = 1.0 - fog_t2;
    }
    let plane = uniforms.mirror_center;
    if (plane.w > 0.0 && geom_n.y > 0.75 && material_u.alpha_params.w == 0.0) {
        let extent = uniforms.mirror_extent;
        let local = input.world_pos - plane.xyz;
        if (all(abs(local) <= extent.xyz)) {
            let texel = vec2<f32>(1.0) / vec2<f32>(textureDimensions(mirror_tex));
            let uv = input.clip_position.xy * uniforms.mirror_clock.zw;
            let t = uniforms.mirror_clock.x;
            let wave = vec2<f32>(sin(local.x * 5.3 + local.z * 1.7 + t),
                                 sin(local.x * 9.7 - local.z * 2.1 - 1.6 * t));
            let drift = (wave + n.xz * 25.0) * extent.w;
            // The shared equirectangular sampler repeats in U. Keep the linear
            // footprint inside the capture even on small or scaled targets.
            let sample_uv = clamp(vec2<f32>(uv.x, 1.0 - uv.y) + drift,
                                  0.5 * texel, vec2<f32>(1.0) - 0.5 * texel);
            var reflected = textureSampleLevel(mirror_tex, env_sampler, sample_uv, 0.0).rgb;
            if (uniforms.mirror_clock.y > 0.5) {
                // Water retains its base color at normal incidence. Replace the
                // existing environment highlight without adding it a second time.
                let incidence = mix(max(dot(geom_n, v), 0.0), ndotv, 0.25);
                let f1 = 1.0 - clamp(incidence, 0.0, 1.0);
                let f2 = f1 * f1;
                let fresnel = 0.02 + 0.98 * (f2 * f2 * f1);
                reflected = mix(linear_color - env_spec * fog_transmission, reflected, fresnel);
            }
            linear_color = mix(linear_color, reflected, plane.w);
        }
    }
    let color = select(aces_tonemap(linear_color), linear_color, uniforms.fog_params.z > 0.5);
    let out_alpha = select(1.0, base_color.a, alpha_mode > 1.5);
    return vec4<f32>(color, out_alpha);
}
