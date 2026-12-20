@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var filtering: sampler;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) tint: vec4<f32>,
    @location(1) uv: vec2<f32>,
}

@vertex
fn vertex(@location(0) pos: vec2<f32>, @location(1) tint: vec4<f32>, @location(2) uv: vec2<f32>) -> Varyings {
    return Varyings(vec4<f32>(pos, 0., 1.), tint, uv);
}

@fragment
fn fragment(v: Varyings) -> @location(0) vec4<f32> {
    return textureSample(image, filtering, v.uv) * v.tint;
}
