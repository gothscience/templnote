@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;

struct Fx {
    // Crossfade alpha: 1.0 = fully opaque scene, 0.0 = pure background.
    alpha: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(2) var<uniform> fx: Fx;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    // Fullscreen triangle; uv.y is flipped because texture coordinates
    // have their origin at the top-left while NDC has it bottom-left.
    var positions = array<vec2<f32>, 3>(
        vec2(-1.0, -1.0),
        vec2(3.0, -1.0),
        vec2(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2(0.0, 1.0),
        vec2(2.0, 1.0),
        vec2(0.0, -1.0),
    );
    var out: VertexOut;
    out.clip_pos = vec4(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let c = textureSample(scene, scene_sampler, in.uv);
    // Page-crossfade: mix scene toward the clear colour by fx.alpha.
    return vec4<f32>(mix(vec3<f32>(0.098), c.rgb, fx.alpha), 1.0);
}
