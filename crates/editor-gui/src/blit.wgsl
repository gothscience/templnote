@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;

struct Fx {
    // GPU crossfade between the previous and current scene textures:
    // 0.0 = previous scene, 1.0 = current scene. Never mixes toward
    // a background colour (no full-screen dim/flash).
    t: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(2) var<uniform> fx: Fx;
@group(0) @binding(3) var prev_scene: texture_2d<f32>;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    // Fullscreen triangle; uv.y is flipped because texture coordinates
    // have the origin at the top-left while NDC has it bottom-left.
    var positions = array<vec2<f32>, 3>(
        vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2(0.0, 1.0), vec2(2.0, 1.0), vec2(0.0, -1.0),
    );
    var out: VertexOut;
    out.clip_pos = vec4<f32>(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let cur = textureSample(scene, scene_sampler, in.uv);
    if (fx.t >= 0.999) {
        return vec4<f32>(cur.rgb, 1.0);
    }
    let prev = textureSample(prev_scene, scene_sampler, in.uv);
    return vec4<f32>(mix(prev.rgb, cur.rgb, fx.t), 1.0);
}
