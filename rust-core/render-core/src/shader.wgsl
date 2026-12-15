struct ScreenUniform {
    screen_size: vec2<f32>,
    _pad: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> u_screen: ScreenUniform;

@group(1) @binding(0)
var atlas_tex: texture_2d<f32>;

@group(1) @binding(1)
var atlas_sampler: sampler;

struct VertexInput {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) mode: u32,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) mode: u32,
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    let ndc_x = (input.pos.x / u_screen.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (input.pos.y / u_screen.screen_size.y) * 2.0;
    out.clip_position = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = input.uv;
    out.color = input.color;
    out.mode = input.mode;
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    if input.mode == 0u {
        return input.color;
    }
    let texel = textureSample(atlas_tex, atlas_sampler, input.uv);
    if input.mode == 1u {
        return vec4<f32>(input.color.rgb, input.color.a * texel.a);
    }
    return vec4<f32>(texel.rgb, texel.a * input.color.a);
}
