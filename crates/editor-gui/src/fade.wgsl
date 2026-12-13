struct Globals {
    screen_size: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

// Same instance layout as quad.wgsl; color.a carries the vertical
// fraction where the fade starts (alpha reaches 1.0 at the bottom).
struct QuadInstance {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: QuadInstance) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );
    let uv = corners[vid];
    let pixel_pos = inst.pos + uv * inst.size;
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;
    var out: VertexOut;
    out.clip_pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = uv;
    out.color = inst.color;
    return out;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let a = smoothstep(in.color.a, 1.0, in.uv.y);
    // Per-pixel dither breaks up 8-bit banding on the long fade.
    let dither = (hash12(in.clip_pos.xy) - 0.5) * (1.5 / 255.0);
    return vec4<f32>(in.color.rgb + vec3<f32>(dither), a);
}
