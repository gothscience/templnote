struct Globals {
    screen_size: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

// Same instance layout as quad.wgsl, repurposed for a single
// soft blurred shadow: color.r/g carry the blur radius and
// corner radius in physical pixels (value = px / 255), color.b
// is unused, color.a is the peak alpha. The quad is expanded
// by the blur radius around the card; alpha falls off smoothly
// across the rounded-rect signed distance field. (Output RGB
// is always black; only alpha matters.)
struct QuadInstance {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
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
    out.size = inst.size;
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
    let blur = max(in.color.r * 255.0, 0.001);
    let radius = min(in.color.g * 255.0, min(in.size.x, in.size.y) * 0.5);
    let half = in.size * 0.5;
    let p = in.uv * in.size - half;
    let q = abs(p) - (half - vec2<f32>(radius));
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    let a = (1.0 - smoothstep(-blur, blur, d)) * in.color.a;
    // Per-pixel dither breaks up banding in the long falloff.
    let dither = (hash12(in.clip_pos.xy) - 0.5) * (1.5 / 255.0);
    return vec4<f32>(vec3<f32>(0.0), clamp(a + dither * a, 0.0, 1.0));
}
