struct PostUniforms {
    params0: vec4<f32>, // x: exposure, y: bloom_intensity, z: bloom_threshold, w: tonemap (1.0/0.0)
    params1: vec4<f32>, // xy: blur step texel direction (dx, dy), z: ssao_intensity, w: unused
};

@group(0) @binding(0)
var src_tex: texture_2d<f32>;
@group(0) @binding(1)
var bloom_tex: texture_2d<f32>;
@group(0) @binding(2)
var post_sampler: sampler;
@group(0) @binding(3)
var<uniform> post_u: PostUniforms;
@group(0) @binding(4)
var ssao_tex: texture_2d<f32>;

struct FullscreenOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> FullscreenOut {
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

fn aces_filmic(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_bright_extract(input: FullscreenOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, post_sampler, input.uv).rgb;
    let lum = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    let threshold = post_u.params0.z;
    let knee = 0.25;
    let soft = clamp((lum - threshold + knee) / (2.0 * knee + 0.0001), 0.0, 1.0);
    let contrib = max(lum - threshold, 0.0) + soft * soft * knee;
    let scale = contrib / max(lum, 0.0001);
    return vec4<f32>(c * scale, 1.0);
}

// Keep the center depth for the second axis. Sky and view weapons use zero.
@fragment
fn fs_ao_blur(input: FullscreenOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(input.pos.xy);
    let limit = vec2<i32>(textureDimensions(src_tex)) - vec2<i32>(1);
    let dir = vec2<i32>(sign(post_u.params1.xy));
    let center = textureLoad(src_tex, px, 0).rg;
    var sum = center.r;
    var weight = 1.0;
    for (var i = -2; i <= 2; i++) {
        if (i == 0) { continue; }
        let sample = textureLoad(src_tex, clamp(px + dir * i, vec2<i32>(0), limit), 0).rg;
        let dz = abs(center.g - sample.g);
        let w = (1.0 - smoothstep(0.02, 0.04 + center.g * 0.035, dz)) * (1.0 - 0.32 * f32(abs(i)));
        sum += sample.r * w;
        weight += w;
    }
    return vec4<f32>(sum / weight, center.g, 0.0, 1.0);
}

@fragment
fn fs_blur(input: FullscreenOut) -> @location(0) vec4<f32> {
    let dir = post_u.params1.xy;
    var acc = textureSample(src_tex, post_sampler, input.uv).rgb * 0.22702703;
    acc += textureSample(src_tex, post_sampler, input.uv + dir * 1.3846154).rgb * 0.31621622;
    acc += textureSample(src_tex, post_sampler, input.uv - dir * 1.3846154).rgb * 0.31621622;
    acc += textureSample(src_tex, post_sampler, input.uv + dir * 3.2307692).rgb * 0.07027027;
    acc += textureSample(src_tex, post_sampler, input.uv - dir * 3.2307692).rgb * 0.07027027;
    return vec4<f32>(acc, 1.0);
}

@fragment
fn fs_composite(input: FullscreenOut) -> @location(0) vec4<f32> {
    let scene = textureSample(src_tex, post_sampler, input.uv);
    let bloom = textureSample(bloom_tex, post_sampler, input.uv).rgb;
    let exposure = post_u.params0.x;
    let bloom_intensity = post_u.params0.y;
    let use_tonemap = post_u.params0.w > 0.5;
    let ssao_intensity = post_u.params1.z;
    var ao_factor: f32 = 1.0;
    if (ssao_intensity > 0.001) {
        let ao_raw = textureSample(ssao_tex, post_sampler, input.uv).r;
        ao_factor = clamp(1.0 - (1.0 - ao_raw) * ssao_intensity, 0.12, 1.0);
    }
    let hdr = (scene.rgb * ao_factor + bloom * bloom_intensity) * exposure;
    let rgb = select(clamp(hdr, vec3<f32>(0.0), vec3<f32>(1.0)), aces_filmic(hdr), use_tonemap);
    return vec4<f32>(rgb, scene.a);
}
