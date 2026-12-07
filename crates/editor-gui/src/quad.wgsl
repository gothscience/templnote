struct Globals {
    screen_size: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct QuadInstance {
    @location(0) pos: vec2<f32>,   // Top-left corner in pixels
    @location(1) size: vec2<f32>,  // Width and height in pixels
    @location(2) color: vec4<f32>, // RGBA (0.0 .. 1.0)
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: QuadInstance) -> VertexOut {
    // 6 vertices = 2 triangles forming a unit square [0..1, 0..1]
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );

    let pixel_pos = inst.pos + corners[vid] * inst.size;
    // Convert pixel coordinates (top-left origin, +Y down) to GPU NDC (-1..1, +Y up)
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;

    var out: VertexOut;
    out.clip_pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.color = inst.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
