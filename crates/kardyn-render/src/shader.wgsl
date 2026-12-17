struct PointLight {
    pos_range: vec4<f32>,       // xyz: world pos, w: max range
    color_intensity: vec4<f32>, // rgb: color, w: intensity
    spot_dir_cos: vec4<f32>,    // xyz: unit spotlight dir, w: cos(outer_cone) or -2.0 for point light
};

struct Uniforms {
    view_proj: mat4x4<f32>,
    light_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,       // xyz: unit vector toward light, w: intensity
    light_color: vec4<f32>,     // rgb: color, w: shadows_enabled (1.0 / 0.0)
    mode_flags: vec4<f32>,      // x: 1.0 = 3D PBR, 0.0 = 2D unlit; y: active point light count
    fog_color: vec4<f32>,       // rgb: linear fog color, w: fog_enabled (1.0 / 0.0)
    fog_params: vec4<f32>,      // x: fog_start, y: fog_end, z: hdr_mode (1.0 skips inline tonemap)
    sky_top_col: vec4<f32>,     // rgb: linear zenith sky tint, w: enabled (1.0/0.0)
    sky_horizon_col: vec4<f32>, // rgb: linear horizon sky tint, w: unused
    point_lights: array<PointLight, 8>,
};

struct MaterialUniforms {
    emissive_and_normal_scale: vec4<f32>, // xyz: emissive RGB, w: normal_scale (0.0 disables normal map)
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;
@group(0) @binding(1)
var shadow_map: texture_depth_2d;
@group(0) @binding(2)
var shadow_sampler: sampler_comparison;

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

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec2<f32>, // [metallic, roughness] (roughness < 0.01 = unlit glowing particle)
    @location(5) tangent: vec4<f32>,  // [tx, ty, tz, handedness]
};

struct VertexOut {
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
    // Cofactor matrix preserves normals accurately under non-uniform scaling and mirroring.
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

fn sample_shadow_pcf(world_pos: vec3<f32>, world_normal: vec3<f32>, l: vec3<f32>) -> f32 {
    if (uniforms.light_color.w < 0.5) {
        return 1.0;
    }
    let ndotl = max(dot(world_normal, l), 0.0);
    let offset_pos = world_pos + world_normal * (0.025 + 0.03 * (1.0 - ndotl));
    let light_clip = uniforms.light_view_proj * vec4<f32>(offset_pos, 1.0);
    let ndc = light_clip.xyz / light_clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z;

    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || depth <= 0.0 || depth >= 1.0) {
        return 1.0;
    }

    let texel = vec2<f32>(1.0 / 2048.0, 1.0 / 2048.0);
    var sum: f32 = 0.0;
    for (var y: i32 = -1; y <= 1; y = y + 1) {
        for (var x: i32 = -1; x <= 1; x = x + 1) {
            let sample_uv = uv + vec2<f32>(f32(x), f32(y)) * texel * 1.5;
            sum += textureSampleCompare(shadow_map, shadow_sampler, sample_uv, depth - 0.0008);
        }
    }
    return sum / 9.0;
}

fn distribution_ggx(ndoth: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    return a2 / (PI * denom * denom + 0.0001);
}

fn geometry_schlick_ggx(ndotv: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) / 8.0;
    return ndotv / (ndotv * (1.0 - k) + k + 0.0001);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn cook_torrance_brdf(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
    ndotv: f32,
) -> vec3<f32> {
    let ndotl = max(dot(n, l), 0.0);
    if (ndotl <= 0.0) {
        return vec3<f32>(0.0);
    }
    let h = normalize(v + l);
    let ndoth = max(dot(n, h), 0.0);
    let hdotv = max(dot(h, v), 0.0);
    let ndf = distribution_ggx(ndoth, roughness);
    let g = geometry_schlick_ggx(ndotv, roughness) * geometry_schlick_ggx(ndotl, roughness);
    let f = fresnel_schlick(hdotv, f0);
    let spec = (ndf * g * f) / (4.0 * ndotv * ndotl + 0.001);
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    let diffuse = kd * albedo / PI;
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

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    let tex_sample = textureSample(albedo_tex, albedo_sampler, input.uv);
    let base_color = tex_sample * input.color;
    if (base_color.a < 0.02) {
        discard;
    }

    if (uniforms.mode_flags.x < 0.5) {
        return base_color;
    }

    let map_n_sample = textureSample(normal_tex, pbr_sampler, input.uv).xyz;
    let mr_sample = textureSample(mr_tex, pbr_sampler, input.uv);

    // Self-lit 3D glowing particle billboard path (roughness < 0.01 cannot occur on validated PBR materials).
    if (input.material.y < 0.01) {
        let centered = (input.uv - vec2<f32>(0.5, 0.5)) * 2.0;
        let radial = 1.0 - dot(centered, centered);
        if (radial <= 0.0) {
            discard;
        }
        let glow = radial * radial;
        let raw_glow = base_color.rgb * (1.2 + glow * 1.4);
        let out_rgb = select(aces_tonemap(raw_glow), raw_glow, uniforms.fog_params.z > 0.5);
        return vec4<f32>(out_rgb, base_color.a * glow);
    }

    let geom_n = normalize(input.world_normal);
    var n = geom_n;
    let ns = material_u.emissive_and_normal_scale.w;

    if (ns > 0.0) {
        let raw_t = input.world_tangent.xyz;
        let ortho_t = raw_t - geom_n * dot(geom_n, raw_t);
        let t_len = length(ortho_t);
        if (t_len > 0.0001) {
            let t = ortho_t / t_len;
            let b = cross(geom_n, t) * input.world_tangent.w;
            let map_n_raw = map_n_sample * 2.0 - vec3<f32>(1.0);
            let map_n = normalize(vec3<f32>(map_n_raw.xy * ns, max(map_n_raw.z, 0.001)));
            n = normalize(t * map_n.x + b * map_n.y + geom_n * map_n.z);
        }
    }

    let v = normalize(uniforms.camera_pos.xyz - input.world_pos);
    let l = normalize(uniforms.light_dir.xyz);

    let albedo = base_color.rgb;
    let metallic = clamp(input.material.x * mr_sample.b, 0.0, 1.0);
    let roughness = clamp(input.material.y * mr_sample.g, 0.04, 1.0);
    let ndotv = max(dot(n, v), 0.001);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    let shadow = sample_shadow_pcf(input.world_pos, geom_n, l);
    let radiance = uniforms.light_color.rgb * uniforms.light_dir.w;
    var direct = cook_torrance_brdf(n, v, l, albedo, metallic, roughness, f0, ndotv) * radiance * shadow;

    // Accumulate up to 8 dynamic point lights or cone spotlights with smooth range falloff.
    let point_count = min(u32(uniforms.mode_flags.y + 0.5), 8u);
    for (var i: u32 = 0u; i < point_count; i = i + 1u) {
        let pl = uniforms.point_lights[i];
        let to_light = pl.pos_range.xyz - input.world_pos;
        let dist = length(to_light);
        let range = max(pl.pos_range.w, 0.001);
        if (dist < range && dist > 0.0001) {
            let pl_dir = to_light / dist;
            let falloff = clamp(1.0 - dist / range, 0.0, 1.0);
            var atten = (falloff * falloff) / (1.0 + dist * dist * 0.22);
            if (pl.spot_dir_cos.w > -1.5) {
                let spot_cos = dot(-pl_dir, normalize(pl.spot_dir_cos.xyz));
                let outer_cos = pl.spot_dir_cos.w;
                let inner_cos = mix(outer_cos, 1.0, 0.28);
                atten *= smoothstep(outer_cos, inner_cos, spot_cos);
            }
            if (atten > 0.0001) {
                let pl_rad = pl.color_intensity.rgb * pl.color_intensity.w * atten;
                direct += cook_torrance_brdf(n, v, pl_dir, albedo, metallic, roughness, f0, ndotv) * pl_rad;
            }
        }
    }

    // Sky-tinted hemisphere ambient + specular IBL reflection, modulated by baked ORM occlusion (R).
    let ao = clamp(mr_sample.r, 0.0, 1.0);
    let hemi = n.y * 0.5 + 0.5;
    let default_ground = vec3<f32>(0.15, 0.17, 0.22);
    let default_zenith = vec3<f32>(0.42, 0.48, 0.58);
    let sky_ground = mix(default_ground, max(uniforms.sky_horizon_col.rgb * 0.65, vec3<f32>(0.08, 0.09, 0.12)), uniforms.sky_top_col.w);
    let sky_zenith = mix(default_zenith, max(uniforms.sky_top_col.rgb * 1.15 + uniforms.sky_horizon_col.rgb * 0.35, vec3<f32>(0.16, 0.18, 0.24)), uniforms.sky_top_col.w);
    let hemi_color = mix(sky_ground, sky_zenith, hemi);
    let ambient = hemi_color * albedo * (1.0 - metallic * 0.45) * ao;
    let refl = reflect(-v, n);
    let refl_t = clamp(refl.y * 0.5 + 0.5, 0.0, 1.0);
    let env_tint = mix(sky_ground * 1.1, sky_zenith * 1.35, refl_t);
    let env_spec = fresnel_schlick(ndotv, f0) * env_tint * (1.0 - roughness) * 0.65 * ao;

    let fill_l = normalize(vec3<f32>(-0.65, 0.35, -0.55));
    let fill_ndotl = max(dot(n, fill_l), 0.0);
    let kd_fill = (1.0 - metallic) * albedo / PI;
    let fill = kd_fill * vec3<f32>(0.30, 0.38, 0.52) * fill_ndotl;

    let emissive = material_u.emissive_and_normal_scale.xyz;
    var linear_color = ambient + env_spec + direct + fill + emissive;
    if (uniforms.fog_color.w > 0.5) {
        let cam_dist = length(uniforms.camera_pos.xyz - input.world_pos);
        let fog_range = max(uniforms.fog_params.y - uniforms.fog_params.x, 0.001);
        let fog_t = clamp((cam_dist - uniforms.fog_params.x) / fog_range, 0.0, 1.0);
        linear_color = mix(linear_color, uniforms.fog_color.rgb, fog_t * fog_t);
    }
    let color = select(aces_tonemap(linear_color), linear_color, uniforms.fog_params.z > 0.5);
    return vec4<f32>(color, base_color.a);
}
