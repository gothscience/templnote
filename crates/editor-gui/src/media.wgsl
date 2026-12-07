@group(0) @binding(0) var media_tex: texture_2d<f32>;
@group(0) @binding(1) var media_sampler: sampler;

struct Globals {
    screen_size: vec2<f32>,
};
@group(1) @binding(0) var<uniform> globals: Globals;

struct MediaQuad {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv_offset: vec2<f32>,
    @location(3) uv_scale: vec2<f32>,
    @location(4) tint: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, quad: MediaQuad) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0),
    );
    let corner = corners[vid];
    let pixel_pos = quad.pos + corner * quad.size;
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;
    var out: VertexOut;
    out.clip_pos = vec4(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = quad.uv_offset + corner * quad.uv_scale;
    out.tint = quad.tint;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return textureSample(media_tex, media_sampler, in.uv) * in.tint;
}
