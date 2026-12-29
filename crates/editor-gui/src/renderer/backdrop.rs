//! App background: a user wallpaper (fill/crop) or a preset
//! gradient, heavily blurred and shown through frosted editor/panel
//! surfaces. The blurred background lives in a quarter-resolution
//! texture; frosted rects are drawn into the cached scene texture
//! (tinted samples of the blurred bg) before normal quads/text, so
//! the scene cache still works and popups/text stay crisp.

use std::path::PathBuf;
use wgpu::util::DeviceExt as _;

const BG_SHADER: &str = r#"
struct BgU {
    src_size: vec2<f32>,
    dst_size: vec2<f32>,
    stops: array<vec4<f32>, 6>,
    band: vec4<f32>,
    use_image: f32,
    pattern: f32,
    _p1: vec2<f32>,
    _p0: vec3<f32>,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: BgU;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0), vec2<f32>(2.0, 1.0), vec2<f32>(0.0, -1.0),
    );
    var out: VertexOut;
    out.clip_pos = vec4<f32>(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}
fn mesh_lobe(p: vec2<f32>, center: vec2<f32>, radius: vec2<f32>) -> f32 {
    let q = (p - center) / radius;
    return exp(-dot(q, q));
}
fn warp_field(uv: vec2<f32>, amp: f32, freq: f32) -> vec2<f32> {
    let w1 = vec2<f32>(
        sin(uv.y * freq * 1.15 + uv.x * freq * 0.55),
        cos(uv.x * freq * 1.05 - uv.y * freq * 0.60),
    );
    let p = uv + w1 * amp;
    let w2 = vec2<f32>(
        cos(p.y * freq * 1.9 - p.x * freq * 0.8),
        sin(p.x * freq * 1.8 + p.y * freq * 0.75),
    );
    return p + w2 * (amp * 0.4);
}
fn bg_mesh(uv: vec2<f32>) -> vec3<f32> {
    let p = warp_field(uv, 0.085, 3.2);
    let base_t = clamp(p.y * 0.65 + p.x * 0.35, 0.0, 1.0);
    var col = mix(u.stops[0].rgb, u.stops[1].rgb, smoothstep(0.0, 1.0, base_t));
    col = mix(col, u.stops[2].rgb, clamp(mesh_lobe(p, vec2<f32>(0.18, 0.24), vec2<f32>(0.52, 0.46)) * 0.82, 0.0, 1.0));
    col = mix(col, u.stops[3].rgb, clamp(mesh_lobe(p, vec2<f32>(0.82, 0.22), vec2<f32>(0.50, 0.48)) * 0.78, 0.0, 1.0));
    col = mix(col, u.stops[4].rgb, clamp(mesh_lobe(p, vec2<f32>(0.26, 0.80), vec2<f32>(0.56, 0.44)) * 0.74, 0.0, 1.0));
    col = mix(col, u.stops[5].rgb, clamp(mesh_lobe(p, vec2<f32>(0.78, 0.74), vec2<f32>(0.54, 0.50)) * 0.76, 0.0, 1.0));
    return col;
}
fn bg_strata(uv: vec2<f32>) -> vec3<f32> {
    // Soft warm watercolor wash with undulating horizontal strata.
    let und = sin(uv.x * 3.1 + sin(uv.x * 1.4) * 1.2) * 0.09
        + cos(uv.x * 6.0 + uv.y * 2.1) * 0.035;
    let y = uv.y + und;
    var col = mix(u.stops[0].rgb, u.stops[1].rgb, smoothstep(0.0, 0.34, y));
    col = mix(col, u.stops[2].rgb, smoothstep(0.22, 0.56, y));
    col = mix(col, u.stops[3].rgb, smoothstep(0.45, 0.78, y));
    col = mix(col, u.stops[4].rgb, smoothstep(0.68, 1.02, y));
    // Warm sunlit wash drifting across the upper-right / lower-left.
    col = mix(col, u.stops[5].rgb, mesh_lobe(uv, vec2<f32>(0.78, 0.36), vec2<f32>(0.55, 0.38)) * 0.62);
    col = mix(col, u.stops[2].rgb, mesh_lobe(uv, vec2<f32>(0.20, 0.72), vec2<f32>(0.48, 0.32)) * 0.45);
    return col;
}
fn bg_ridge(uv: vec2<f32>) -> vec3<f32> {
    // Sweeping curved optical ridge splitting cool/upper and warm/lower fields,
    // blending crisp contoured edges with wide creamy glows.
    let p = warp_field(uv, 0.06, 2.6);
    let ridge_y = 0.44 + 0.14 * sin(uv.x * 4.4 - 0.6) - 0.09 * cos(uv.x * 2.3 + 0.4)
        + 0.035 * sin(uv.x * 10.5 + uv.y * 2.5);
    let d = uv.y - ridge_y;
    let upper = mix(
        u.stops[0].rgb,
        u.stops[1].rgb,
        clamp(mesh_lobe(p, vec2<f32>(0.74, 0.18), vec2<f32>(0.46, 0.36)) * 0.95, 0.0, 1.0),
    );
    let upper2 = mix(
        upper,
        u.stops[4].rgb,
        clamp(mesh_lobe(p, vec2<f32>(0.22, 0.16), vec2<f32>(0.42, 0.34)) * 0.80, 0.0, 1.0),
    );
    var lower = mix(
        u.stops[3].rgb,
        u.stops[2].rgb,
        clamp(smoothstep(-0.08, 0.35, uv.x * 0.7 + uv.y * 0.3), 0.0, 1.0),
    );
    lower = mix(
        lower,
        u.stops[5].rgb,
        clamp(mesh_lobe(p, vec2<f32>(0.56, 0.74), vec2<f32>(0.42, 0.30)) * 0.92, 0.0, 1.0),
    );
    // Sharper fold right along the ridge, softer glow further away.
    let split = smoothstep(-0.075, 0.085, d);
    var col = mix(upper2, lower, split);
    // Luminous prism ribbon hugging the curved ridge.
    let halo = exp(-(d * d) / 0.016);
    col = mix(col, u.stops[2].rgb, halo * 0.55);
    return col;
}
fn bg_aurora(uv: vec2<f32>) -> vec3<f32> {
    // Flowing diagonal northern-lights curtains and glowing ribbons.
    let p = warp_field(uv, 0.075, 2.8);
    let base = mix(u.stops[0].rgb, u.stops[1].rgb, smoothstep(0.0, 1.0, p.y));
    var col = mix(base, u.stops[3].rgb, mesh_lobe(p, vec2<f32>(0.80, 0.25), vec2<f32>(0.55, 0.45)) * 0.75);
    let flow = p.x * 4.2 + p.y * 1.4;
    let curtain1 = pow(max(sin(flow + sin(p.y * 3.8) * 1.5), 0.0), 2.2);
    let curtain2 = pow(max(sin(flow * 1.35 - 2.1 + cos(p.y * 3.1) * 1.2), 0.0), 2.6);
    let curtain3 = pow(max(cos(p.x * 5.0 - p.y * 2.2), 0.0), 3.0);
    let vert_fade = smoothstep(-0.1, 0.45, 1.0 - uv.y) * smoothstep(-0.05, 0.30, uv.y);
    col = mix(col, u.stops[2].rgb, clamp(curtain1 * (0.45 + 0.55 * vert_fade) * 0.85, 0.0, 1.0));
    col = mix(col, u.stops[4].rgb, clamp(curtain2 * 0.72, 0.0, 1.0));
    col = mix(col, u.stops[5].rgb, clamp(curtain3 * 0.52, 0.0, 1.0));
    return col;
}
fn bg_waves(uv: vec2<f32>) -> vec3<f32> {
    // Swirling fluid currents with overlapping caustic wave bands.
    let p = warp_field(uv, 0.11, 3.4);
    let wave_a = 0.5 + 0.5 * sin(p.x * 5.2 + p.y * 2.8 + sin(p.y * 4.5) * 1.2);
    let wave_b = 0.5 + 0.5 * cos(p.y * 4.6 - p.x * 3.1 + cos(p.x * 3.8) * 1.1);
    var col = mix(u.stops[0].rgb, u.stops[1].rgb, smoothstep(0.15, 0.85, wave_a));
    col = mix(col, u.stops[2].rgb, pow(wave_b, 1.6) * 0.76);
    col = mix(col, u.stops[3].rgb, mesh_lobe(p, vec2<f32>(0.24, 0.28), vec2<f32>(0.48, 0.42)) * 0.72);
    col = mix(col, u.stops[4].rgb, smoothstep(0.55, 0.96, wave_a * wave_b * 1.45) * 0.68);
    col = mix(col, u.stops[5].rgb, mesh_lobe(p, vec2<f32>(0.78, 0.76), vec2<f32>(0.50, 0.44)) * 0.68);
    return col;
}
fn bg_bloom(uv: vec2<f32>) -> vec3<f32> {
    // Molten radial bloom with an angled optical light-leak sweep.
    let p = warp_field(uv, 0.07, 2.4);
    let dist_main = length((p - vec2<f32>(0.34, 0.68)) / vec2<f32>(0.68, 0.58));
    var col = mix(u.stops[2].rgb, u.stops[1].rgb, smoothstep(0.0, 0.72, dist_main));
    col = mix(col, u.stops[0].rgb, smoothstep(0.52, 1.22, dist_main));
    // Secondary hot core and sweeping diagonal light leak.
    let leak_d = (p.x * 0.65 - p.y * 0.76) + 0.18;
    let leak = exp(-(leak_d * leak_d) / 0.045);
    col = mix(col, u.stops[3].rgb, mesh_lobe(p, vec2<f32>(0.74, 0.30), vec2<f32>(0.44, 0.42)) * 0.85);
    col = mix(col, u.stops[4].rgb, clamp(leak * 0.70, 0.0, 1.0));
    col = mix(col, u.stops[5].rgb, mesh_lobe(p, vec2<f32>(0.82, 0.78), vec2<f32>(0.46, 0.40)) * 0.65);
    return col;
}
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if (u.use_image > 0.5) {
        // Cover fit: crop the longer axis to fill the window.
        let dst_ar = u.dst_size.x / u.dst_size.y;
        let src_ar = u.src_size.x / u.src_size.y;
        var uv = in.uv;
        if (dst_ar > src_ar) {
            uv.y = 0.5 + (uv.y - 0.5) * (src_ar / dst_ar);
        } else {
            uv.x = 0.5 + (uv.x - 0.5) * (dst_ar / src_ar);
        }
        return vec4<f32>(textureSample(tex, samp, uv).rgb, 1.0);
    }
    var col: vec3<f32>;
    if (u.pattern < 0.5) {
        col = bg_mesh(in.uv);
    } else if (u.pattern < 1.5) {
        col = bg_strata(in.uv);
    } else if (u.pattern < 2.5) {
        col = bg_ridge(in.uv);
    } else if (u.pattern < 3.5) {
        col = bg_aurora(in.uv);
    } else if (u.pattern < 4.5) {
        col = bg_waves(in.uv);
    } else {
        col = bg_bloom(in.uv);
    }
    if (u.band.a > 0.001) {
        let band = pow(max(sin(in.uv.x * 11.0 + in.uv.y * 5.0), 0.0), 2.5);
        col += u.band.rgb * band * u.band.a * 0.45;
    }
    // Subtle anti-banding dither for 8-bit outputs (no visible film grain).
    var p3 = fract(vec3<f32>(in.clip_pos.xy, 0.0).xyx * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    let dither = (fract((p3.x + p3.y) * p3.z) - 0.5) * (1.5 / 255.0);
    return vec4<f32>(col + vec3<f32>(dither), 1.0);
}
"#;

const KAWASE_SHADER: &str = r#"
struct KawaseU {
    texel: vec2<f32>,
    spread: f32,
    mode: f32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: KawaseU;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0), vec2<f32>(2.0, 1.0), vec2<f32>(0.0, -1.0),
    );
    var out: VertexOut;
    out.clip_pos = vec4<f32>(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Dual-Kawase tent taps: 4 diagonal samples. Down passes take
    // the plain average (area-covering at growing offsets); up
    // passes weight the center in (bilinear-ish reconstruction).
    // Repeated down/up across a halving pyramid gives a smooth
    // Gaussian-like blur with no texel-lattice resonance, unlike
    // separable taps repeated on one grid.
    let o = u.texel * u.spread;
    let uv = in.uv;
    let a = textureSample(tex, samp, uv + vec2<f32>(-o.x, -o.y)).rgb;
    let b = textureSample(tex, samp, uv + vec2<f32>(o.x, -o.y)).rgb;
    let c = textureSample(tex, samp, uv + vec2<f32>(-o.x, o.y)).rgb;
    let d = textureSample(tex, samp, uv + vec2<f32>(o.x, o.y)).rgb;
    var col = (a + b + c + d) * 0.25;
    if (u.mode > 0.5) {
        col = mix(textureSample(tex, samp, uv).rgb, col, 0.75);
    }
    return vec4<f32>(col, 1.0);
}
"#;

const FROST_SHADER: &str = r#"
struct Globals {
    screen_size: vec2<f32>,
    transition: f32,
    _pad: f32,
    texel_size: vec2<f32>,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> globals: Globals;
@group(0) @binding(3) var prev_tex: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
}
struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}
@vertex
fn vs_main(in: VsIn, @builtin(vertex_index) vid: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let pixel_pos = in.pos + corners[vid] * in.size;
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;
    var out: VsOut;
    out.clip_pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = pixel_pos / globals.screen_size;
    out.color = in.color;
    return out;
}
fn frost_sample(t: texture_2d<f32>, s: sampler, uv: vec2<f32>) -> vec3<f32> {
    // 4-tap tent filter: at half/quarter blur resolution this
    // averages neighbouring texels, dissolving the texel grid
    // that plain bilinear magnification would show as squares.
    let e = globals.texel_size * 0.5;
    let a = textureSample(t, s, uv + vec2<f32>(-e.x, -e.y)).rgb;
    let b = textureSample(t, s, uv + vec2<f32>(e.x, -e.y)).rgb;
    let c = textureSample(t, s, uv + vec2<f32>(-e.x, e.y)).rgb;
    let d = textureSample(t, s, uv + vec2<f32>(e.x, e.y)).rgb;
    return (a + b + c + d) * 0.25;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bg = frost_sample(tex, samp, in.uv);
    // Frosted glass: the blurred backdrop as-is (no dark tint),
    // crossfading from the previous background during transitions.
    // The quad alpha is the output alpha (blended by the pipeline):
    // static chrome quads push 1.0, popup windows push their current
    // fade alpha so closing animations melt into the scene instead
    // of leaving an opaque rectangle that snaps away at removal.
    let prev = frost_sample(prev_tex, samp, in.uv);
    // Tiny per-pixel dither breaks up residual texel banding.
    let dither = (hash12(in.clip_pos.xy) - 0.5) * (1.5 / 255.0);
    let col = mix(prev, bg, globals.transition) + vec3<f32>(dither);
    return vec4<f32>(col, in.color.a);
}
"#;

const ROUNDED_FROST_SHADER: &str = r#"
struct Globals {
    screen_size: vec2<f32>,
    transition: f32,
    _pad: f32,
    texel_size: vec2<f32>,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> globals: Globals;
@group(0) @binding(3) var prev_tex: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) params: vec2<f32>,
}
struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) size: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) params: vec2<f32>,
}
@vertex
fn vs_main(in: VsIn, @builtin(vertex_index) vid: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let local_pos = corners[vid] * in.size;
    let pixel_pos = in.pos + local_pos;
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;
    var out: VsOut;
    out.clip_pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = pixel_pos / globals.screen_size;
    out.local_pos = local_pos;
    out.size = in.size;
    out.color = in.color;
    out.border_color = in.border_color;
    out.params = in.params;
    return out;
}
fn frost_sample(t: texture_2d<f32>, s: sampler, uv: vec2<f32>) -> vec3<f32> {
    let e = globals.texel_size * 0.5;
    let a = textureSample(t, s, uv + vec2<f32>(-e.x, -e.y)).rgb;
    let b = textureSample(t, s, uv + vec2<f32>(e.x, -e.y)).rgb;
    let c = textureSample(t, s, uv + vec2<f32>(-e.x, e.y)).rgb;
    let d = textureSample(t, s, uv + vec2<f32>(e.x, e.y)).rgb;
    return (a + b + c + d) * 0.25;
}
fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}
fn rounded_box_sdf(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let q = abs(p - half_size) - (half_size - vec2<f32>(r));
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let half_size = in.size * 0.5;
    let r = min(in.params.x, min(half_size.x, half_size.y));
    let bw = max(in.params.y, 0.0);
    let d = rounded_box_sdf(in.local_pos, half_size, r);
    let aa = max(fwidth(d), 0.5);
    let outer = 1.0 - smoothstep(-aa, aa, d);
    if outer <= 0.001 {
        discard;
    }
    let bg = frost_sample(tex, samp, in.uv);
    let prev = frost_sample(prev_tex, samp, in.uv);
    let dither = (hash12(in.clip_pos.xy) - 0.5) * (1.5 / 255.0);
    var col = mix(prev, bg, globals.transition) + vec3<f32>(dither);
    var alpha = in.color.a;
    if bw > 0.0 && in.border_color.a > 0.001 {
        let inner = 1.0 - smoothstep(-aa, aa, d + bw);
        let border_mix = (1.0 - inner) * in.border_color.a;
        col = mix(col, in.border_color.rgb, border_mix);
        alpha = max(alpha, border_mix);
    }
    return vec4<f32>(col, alpha * outer);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BgUniforms {
    src_size: [f32; 2],
    dst_size: [f32; 2],
    stops: [[f32; 4]; 6],
    band: [f32; 4],
    use_image: f32,
    pattern: f32,
    _p1: [f32; 2],
    _p0: [f32; 3],
    _pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct KawaseUniforms {
    texel: [f32; 2],
    spread: f32,
    mode: f32,
}

/// Pyramid depth from the Settings blur level (0 = copy-ish,
/// 1 = full 5-level dual-Kawase).
fn kawase_level_count(level: f32) -> usize {
    (1.0 + (level.clamp(0.0, 1.0) * 4.0).round()).clamp(1.0, 5.0) as usize
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrostGlobals {
    screen_size: [f32; 2],
    transition: f32,
    _pad: f32,
    texel_size: [f32; 2],
}

const TRANSITION_DUR: std::time::Duration = std::time::Duration::from_millis(450);

const SLOTS: u64 = 32;
const SLOT_STRIDE: u64 = 256;

type DecodedWallpaper = Option<(Vec<u8>, u32, u32)>;

/// Gradient shown while a wallpaper decodes (never a wrong preset).
const NEUTRAL_LOADING_STOPS: [[f32; 4]; 6] = [[0.02, 0.02, 0.03, 1.0]; 6];

pub struct Backdrop {
    format: wgpu::TextureFormat,
    enabled: bool,
    stops: [[f32; 4]; 6],
    band: [f32; 4],
    pattern: f32,
    image_tex: Option<wgpu::Texture>,
    image_size: (u32, u32),
    /// Path of the currently decoded/cached wallpaper, if any.
    image_path: Option<PathBuf>,
    /// Whether the image (vs gradient) is the active source.
    active_image: bool,
    /// Backdrop blur strength 0..=1 (Settings slider).
    blur_level: f32,
    pending_path: Option<PathBuf>,
    pending_rx: Option<std::sync::mpsc::Receiver<DecodedWallpaper>>,

    dummy_tex: wgpu::Texture,
    prev_tex: Option<wgpu::Texture>,
    source_dirty: bool,
    transition_start: Option<std::time::Instant>,
    src_q: Option<wgpu::Texture>,
    blur_levels: Vec<wgpu::Texture>,
    dims: (u32, u32),
    dirty: bool,
    bg_pipeline: wgpu::RenderPipeline,
    kawase_pipeline: wgpu::RenderPipeline,
    kawase_layout: wgpu::BindGroupLayout,
    frost_pipeline: wgpu::RenderPipeline,
    rounded_frost_pipeline: wgpu::RenderPipeline,
    source_layout: wgpu::BindGroupLayout,
    frost_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    frost_globals: wgpu::Buffer,
    frost_bind_group: Option<wgpu::BindGroup>,
    /// Quarter-res blurred copy of the rendered scene, for popup
    /// windows that frost over actual document content.
    scene_levels: Vec<wgpu::Texture>,
    scene_dims: (u32, u32),
    scene_frost_globals: wgpu::Buffer,
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

impl Backdrop {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Backdrop Source Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<BgUniforms>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });
        let frost_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Backdrop Frost Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<FrostGlobals>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let make_source_pipeline =
            |label: &str, shader_src: &'static str| -> wgpu::RenderPipeline {
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(shader_src.into()),
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(&source_layout)],
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        buffers: &[],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_main"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let bg_pipeline = make_source_pipeline("Backdrop BG", BG_SHADER);
        let kawase_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Backdrop Kawase Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                            KawaseUniforms,
                        >()
                            as u64),
                    },
                    count: None,
                },
            ],
        });
        let kawase_pipeline = {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Backdrop Kawase"),
                source: wgpu::ShaderSource::Wgsl(KAWASE_SHADER.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Backdrop Kawase Pipeline Layout"),
                bind_group_layouts: &[Some(&kawase_layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Backdrop Kawase Pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        // Frost pipeline: textured quads sampling the blurred bg.
        let frost_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Backdrop Frost Shader"),
            source: wgpu::ShaderSource::Wgsl(FROST_SHADER.into()),
        });
        let frost_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Backdrop Frost Layout"),
                bind_group_layouts: &[Some(&frost_layout)],
                immediate_size: 0,
            });
        let quad_layout = wgpu::VertexBufferLayout {
            array_stride: 32,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };
        let frost_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Backdrop Frost Pipeline"),
            layout: Some(&frost_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &frost_shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(quad_layout)],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &frost_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let rounded_frost_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Backdrop Rounded Frost"),
            source: wgpu::ShaderSource::Wgsl(ROUNDED_FROST_SHADER.into()),
        });
        let rounded_quad_layout = wgpu::VertexBufferLayout {
            array_stride: 64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x2,
                },
            ],
        };
        let rounded_frost_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Backdrop Rounded Frost Pipeline"),
                layout: Some(&frost_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &rounded_frost_shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(rounded_quad_layout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &rounded_frost_shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Backdrop Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let dummy_tex = texture(
            device,
            "Backdrop Dummy",
            1,
            1,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            dummy_tex.as_image_copy(),
            &[0, 0, 0, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Backdrop Uniforms"),
            size: SLOTS * SLOT_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frost_globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Backdrop Frost Globals"),
            contents: bytemuck::bytes_of(&FrostGlobals {
                screen_size: [1.0, 1.0],
                transition: 1.0,
                _pad: 0.0,
                texel_size: [1.0, 1.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let scene_frost_globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Scene Frost Globals"),
            contents: bytemuck::bytes_of(&FrostGlobals {
                screen_size: [1.0, 1.0],
                transition: 1.0,
                _pad: 0.0,
                texel_size: [1.0, 1.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            format,
            enabled: false,
            stops: [[0.02, 0.02, 0.03, 1.0]; 6],
            band: [0.0, 0.0, 0.0, 0.0],
            pattern: 0.0,
            image_tex: None,
            image_size: (1, 1),
            image_path: None,
            active_image: false,
            blur_level: 0.6,
            pending_path: None,
            pending_rx: None,
            dummy_tex,
            prev_tex: None,
            source_dirty: false,
            transition_start: None,
            src_q: None,
            blur_levels: Vec::new(),
            dims: (0, 0),
            dirty: true,
            bg_pipeline,
            kawase_pipeline,
            kawase_layout,
            frost_pipeline,
            rounded_frost_pipeline,
            source_layout,
            frost_layout,
            sampler,
            uniform_buffer,
            frost_globals,
            frost_bind_group: None,
            scene_levels: Vec::new(),
            scene_dims: (0, 0),
            scene_frost_globals,
        }
    }

    pub fn has_pending(&self) -> bool {
        self.pending_rx.is_some()
    }

    pub fn set_blur_level(&mut self, level: f32) {
        self.blur_level = level.clamp(0.0, 1.0);
        self.dirty = true;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn frost_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.frost_pipeline
    }

    pub fn rounded_frost_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.rounded_frost_pipeline
    }

    pub fn frost_bind_group(&self) -> Option<&wgpu::BindGroup> {
        self.frost_bind_group.as_ref()
    }

    /// One dual-Kawase pass (down or up) at a single pyramid
    /// level, writing its uniforms into `slot` of the shared
    /// uniform buffer (256-byte stride; passes are sequential so
    /// one slot per chain is enough).
    #[allow(clippy::too_many_arguments)]
    fn kawase_pass(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        source: &wgpu::Texture,
        dest_dims: (u32, u32),
        spread: f32,
        mode: f32,
        slot: u64,
    ) {
        queue.write_buffer(
            &self.uniform_buffer,
            slot * SLOT_STRIDE,
            bytemuck::bytes_of(&KawaseUniforms {
                texel: [
                    1.0 / dest_dims.0.max(1) as f32,
                    1.0 / dest_dims.1.max(1) as f32,
                ],
                spread,
                mode,
            }),
        );
        let view_of = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Kawase Bind Group"),
            layout: &self.kawase_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_of(source)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform_buffer,
                        offset: slot * SLOT_STRIDE,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<KawaseUniforms>() as u64
                        ),
                    }),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Kawase Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view_of(target),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.kawase_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Pyramid level dims from a base size: level i is base >> i.
    fn level_dim(base: (u32, u32), i: usize) -> (u32, u32) {
        ((base.0 >> i).max(1), (base.1 >> i).max(1))
    }

    /// Dual-Kawase blur of a rendered source texture (the cached
    /// scene): downsample pyramid + upsample reconstruction at a
    /// resolution driven by the Settings blur level (0 = sharp,
    /// 1 = heavy frost). Returns a frost bind group sampling the
    /// reconstructed level 0, so popups show the actual content
    /// behind them smoothly blurred. Uniform slot 8 throughout
    /// (the backdrop chain uses slot 1; bg/copy use 0/14).
    pub fn blur_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        phys_w: u32,
        phys_h: u32,
    ) -> Option<wgpu::BindGroup> {
        if phys_w == 0 || phys_h == 0 {
            return None;
        }
        let level = self.blur_level.clamp(0.0, 1.0);
        // Working resolution: full-res at 0, half-res at 1. The
        // first down pass area-averages the full-res source into
        // level 0 (anti-aliased), then the pyramid takes over.
        // Quantized to 1/8 steps so dragging the slider doesn't
        // realloc the pyramid textures on every tick.
        let frac = ((1.0 - 0.5 * level) * 8.0).round() / 8.0;
        let qw = ((phys_w as f32 * frac) as u32).max(1);
        let qh = ((phys_h as f32 * frac) as u32).max(1);
        if self.scene_dims != (qw, qh) || self.scene_levels.len() != 5 {
            let usage =
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            self.scene_levels = (0..5)
                .map(|i| {
                    let (w, h) = Self::level_dim((qw, qh), i);
                    texture(device, "Scene Kawase Level", w, h, self.format, usage)
                })
                .collect();
            self.scene_dims = (qw, qh);
        }
        queue.write_buffer(
            &self.scene_frost_globals,
            0,
            bytemuck::bytes_of(&FrostGlobals {
                screen_size: [phys_w as f32, phys_h as f32],
                transition: 1.0,
                _pad: 0.0,
                texel_size: [1.0 / qw as f32, 1.0 / qh as f32],
            }),
        );
        let levels: Vec<wgpu::Texture> = self.scene_levels.clone();
        let n = kawase_level_count(level);
        let base = 0.5 + level * 1.5;
        let view_of = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        // Down: source -> L0 (area average at frac res; spread
        // collapses to a sharp copy at blur level 0), then
        // L0 -> L1 -> ... with growing offsets.
        let first_spread = if level <= 0.01 { 0.0 } else { 0.5 };
        let mut slot = 16u64;
        self.kawase_pass(
            device,
            queue,
            encoder,
            &levels[0],
            source,
            (qw, qh),
            first_spread,
            0.0,
            slot,
        );
        slot = (slot + 1).min(SLOTS - 1);
        for i in 1..n {
            let dest = Self::level_dim((qw, qh), i);
            self.kawase_pass(
                device,
                queue,
                encoder,
                &levels[i],
                &levels[i - 1],
                dest,
                base * i as f32,
                0.0,
                slot,
            );
            slot = (slot + 1).min(SLOTS - 1);
        }
        // Up: deepest level back to L0 with shrinking offsets.
        for i in (1..n).rev() {
            let dest = Self::level_dim((qw, qh), i - 1);
            self.kawase_pass(
                device,
                queue,
                encoder,
                &levels[i - 1],
                &levels[i],
                dest,
                base * i as f32 * 0.6,
                1.0,
                slot,
            );
            slot = (slot + 1).min(SLOTS - 1);
        }
        Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scene Frost Bind Group"),
            layout: &self.frost_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_of(&levels[0])),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.scene_frost_globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view_of(&levels[0])),
                },
            ],
        }))
    }

    /// Parses `none` / `gradient:N` / `wallpaper:/path`.
    /// Sets a data-driven gradient as the active backdrop
    /// (stops + optional banding tint/strength from theme data).
    /// Any decoded wallpaper stays cached for instant re-use.
    pub fn set_gradient(
        &mut self,
        stops: [[f32; 3]; 6],
        band_color: [f32; 3],
        band_strength: f32,
        pattern: f32,
    ) {
        self.stops = stops.map(|s| [s[0], s[1], s[2], 1.0]);
        self.band = [band_color[0], band_color[1], band_color[2], band_strength];
        self.pattern = pattern;
        self.active_image = false;
        self.enabled = true;
        self.source_dirty = true;
        self.dirty = true;
    }

    /// Wallpaper decoding is asynchronous: this returns instantly
    /// (a gradient shows meanwhile) and `poll` uploads the image
    /// when the decode thread finishes.
    pub fn set_source(&mut self, _device: &wgpu::Device, _queue: &wgpu::Queue, spec: &str) {
        if spec == "none" || spec.is_empty() {
            self.enabled = false;
            self.active_image = false;
            self.source_dirty = true;
            self.pending_rx = None;
            self.pending_path = None;
            self.dirty = true;
            return;
        }
        if let Some(path) = spec.strip_prefix("wallpaper:") {
            let path_buf = PathBuf::from(path);
            self.enabled = true;
            self.active_image = true;
            self.source_dirty = true;
            self.dirty = true;
            if self.image_tex.is_some() && self.image_path.as_ref() == Some(&path_buf) {
                return; // already decoded and cached
            }
            if self.pending_rx.is_some() && self.pending_path.as_ref() == Some(&path_buf) {
                return; // already decoding
            }
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending_rx = Some(rx);
            self.pending_path = Some(path_buf.clone());
            if std::thread::Builder::new()
                .spawn(move || {
                    let result = decode_wallpaper_file(&path_buf);
                    // Hand the image to the UI first; the cache
                    // encode below must not delay its appearance.
                    let _ = tx.send(result.clone());
                    if let Some(decoded) = &result {
                        write_wallpaper_cache(&path_buf, decoded);
                    }
                })
                .is_err()
            {
                self.pending_rx = None;
                self.pending_path = None;
                self.active_image = false;
            }
            return;
        }
        self.enabled = false;
        self.dirty = true;
    }

    /// Polls the decode thread; uploads a finished wallpaper and
    /// returns true when the backdrop visibly changed (caller should
    /// invalidate the cached scene).
    pub fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        let result = match &self.pending_rx {
            Some(rx) => rx.try_recv(),
            None => return false,
        };
        match result {
            Ok(Some((data, w, h))) => {
                let texture = texture(
                    device,
                    "Backdrop Wallpaper",
                    w,
                    h,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                );
                queue.write_texture(
                    texture.as_image_copy(),
                    &data,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
                self.image_tex = Some(texture);
                self.image_size = (w, h);
                self.image_path = self.pending_path.take();
                self.pending_rx = None;
                self.source_dirty = true;
                self.dirty = true;
                true
            }
            Ok(None) => {
                eprintln!("Backdrop: failed to load wallpaper");
                self.pending_rx = None;
                self.pending_path = None;
                self.active_image = false;
                self.source_dirty = true;
                self.dirty = true;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_rx = None;
                self.pending_path = None;
                self.active_image = false;
                self.dirty = true;
                true
            }
        }
    }

    fn ensure_textures(&mut self, device: &wgpu::Device, w: u32, h: u32, queue: &wgpu::Queue) {
        if self.dims == (w, h) && self.src_q.is_some() {
            return;
        }
        let (qw, qh) = ((w / 2).max(1), (h / 2).max(1));
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        self.prev_tex = Some(texture(device, "Backdrop Prev", qw, qh, self.format, usage));
        self.transition_start = None;
        self.src_q = Some(texture(device, "Backdrop SrcQ", qw, qh, self.format, usage));
        self.blur_levels = (1..5)
            .map(|i| {
                let (lw, lh) = Self::level_dim((qw, qh), i);
                texture(device, "Backdrop Kawase Level", lw, lh, self.format, usage)
            })
            .collect();
        self.dims = (w, h);
        self.dirty = true;
        self.frost_bind_group = None;
        queue.write_buffer(
            &self.frost_globals,
            0,
            bytemuck::bytes_of(&FrostGlobals {
                screen_size: [w as f32, h as f32],
                transition: 1.0,
                _pad: 0.0,
                texel_size: [1.0 / qw as f32, 1.0 / qh as f32],
            }),
        );
    }

    pub fn transitioning(&self) -> bool {
        self.transition_start
            .is_some_and(|t| t.elapsed() < TRANSITION_DUR)
    }

    fn transition_eased(&self, now: std::time::Instant) -> f32 {
        match self.transition_start {
            None => 1.0,
            Some(t) => {
                let p = (now.duration_since(t).as_secs_f32() / TRANSITION_DUR.as_secs_f32())
                    .clamp(0.0, 1.0);
                1.0 - (1.0 - p).powi(3)
            }
        }
    }

    /// Recomputes the blurred background when dirty (source or size
    /// changed). Cheap enough to run only on change: a half-res
    /// source pass + dual-Kawase pyramid blur.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        phys_w: u32,
        phys_h: u32,
    ) {
        if !self.enabled || phys_w == 0 || phys_h == 0 {
            return;
        }
        self.ensure_textures(device, phys_w, phys_h, queue);
        // Crossfade progress is pushed every full frame while a
        // transition runs (the caller keeps re-rendering meanwhile).
        if self.transition_start.is_some() {
            let now = std::time::Instant::now();
            let eased = self.transition_eased(now);
            queue.write_buffer(
                &self.frost_globals,
                0,
                bytemuck::bytes_of(&FrostGlobals {
                    screen_size: [phys_w as f32, phys_h as f32],
                    transition: eased,
                    _pad: 0.0,
                    texel_size: [2.0 / phys_w as f32, 2.0 / phys_h as f32],
                }),
            );
            if eased >= 1.0 {
                self.transition_start = None;
            }
        }
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let (Some(src_q), Some(prev_tex)) = (self.src_q.clone(), self.prev_tex.clone()) else {
            return;
        };
        let blur_levels: Vec<wgpu::Texture> = self.blur_levels.clone();
        let (qw, qh) = ((phys_w / 2).max(1), (phys_h / 2).max(1));
        let view_of = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());

        // 0) On a source change, copy the currently displayed
        //    blurred background aside and crossfade from it.
        if self.source_dirty {
            queue.write_buffer(
                &self.uniform_buffer,
                14 * SLOT_STRIDE,
                bytemuck::bytes_of(&BgUniforms {
                    src_size: [qw as f32, qh as f32],
                    dst_size: [qw as f32, qh as f32],
                    stops: self.stops,
                    band: self.band,
                    use_image: 1.0,
                    pattern: self.pattern,
                    _p1: [0.0; 2],
                    _p0: [0.0; 3],
                    _pad2: 0.0,
                }),
            );
            let copy_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Backdrop Prev Copy"),
                layout: &self.source_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view_of(&src_q)),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.uniform_buffer,
                            offset: 0,
                            size: std::num::NonZeroU64::new(
                                std::mem::size_of::<BgUniforms>() as u64
                            ),
                        }),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Backdrop Prev Copy Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_of(&prev_tex),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.bg_pipeline);
            pass.set_bind_group(0, &copy_group, &[(14 * SLOT_STRIDE) as u32]);
            pass.draw(0..3, 0..1);
            drop(pass);
            self.transition_start = Some(std::time::Instant::now());
            queue.write_buffer(
                &self.frost_globals,
                0,
                bytemuck::bytes_of(&FrostGlobals {
                    screen_size: [phys_w as f32, phys_h as f32],
                    transition: 0.0,
                    _pad: 0.0,
                    texel_size: [2.0 / phys_w as f32, 2.0 / phys_h as f32],
                }),
            );
        }
        self.source_dirty = false;

        // 1) Source -> src_q (wallpaper cover-crop or gradient).
        {
            queue.write_buffer(
                &self.uniform_buffer,
                0,
                bytemuck::bytes_of(&BgUniforms {
                    src_size: [self.image_size.0 as f32, self.image_size.1 as f32],
                    dst_size: [qw as f32, qh as f32],
                    // Wallpaper selected but not decoded yet: show
                    // neutral dark, never a wrong gradient.
                    stops: if self.active_image && self.image_tex.is_none() {
                        NEUTRAL_LOADING_STOPS
                    } else {
                        self.stops
                    },
                    band: if self.active_image && self.image_tex.is_none() {
                        [0.0, 0.0, 0.0, 0.0]
                    } else {
                        self.band
                    },
                    use_image: if self.active_image && self.image_tex.is_some() {
                        1.0
                    } else {
                        0.0
                    },
                    pattern: self.pattern,
                    _p1: [0.0; 2],
                    _p0: [0.0; 3],
                    _pad2: 0.0,
                }),
            );
            let tex_view = match &self.image_tex {
                Some(t) => view_of(t),
                None => view_of(&self.dummy_tex),
            };
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Backdrop BG Bind Group"),
                layout: &self.source_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&tex_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.uniform_buffer,
                            offset: 0,
                            size: std::num::NonZeroU64::new(
                                std::mem::size_of::<BgUniforms>() as u64
                            ),
                        }),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Backdrop Source Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_of(&src_q),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.bg_pipeline);
            pass.set_bind_group(0, &bind_group, &[0]);
            pass.draw(0..3, 0..1);
        }

        // 2) Dual-Kawase pyramid: src_q (L0) down to the deepest
        //    level and back up, final result lands in src_q.
        //    Procedural gradients are already optically smooth, so keep
        //    their blur gentle (preserve sweeping ridges/curtains/waves)
        //    while wallpapers still get the full Blur slider range.
        {
            let raw_level = self.blur_level.clamp(0.0, 1.0);
            let is_photo = self.active_image && self.image_tex.is_some();
            let level = if is_photo {
                raw_level
            } else {
                raw_level * 0.22
            };
            let n = if is_photo {
                kawase_level_count(level)
            } else {
                2
            };
            let base = if is_photo {
                0.5 + level * 1.5
            } else {
                0.25 + raw_level * 0.85
            };
            let (qw, qh) = ((phys_w / 2).max(1), (phys_h / 2).max(1));
            let mut slot = 1u64;
            for i in 1..n {
                let dest = Self::level_dim((qw, qh), i);
                let source = if i == 1 { &src_q } else { &blur_levels[i - 2] };
                self.kawase_pass(
                    device,
                    queue,
                    encoder,
                    &blur_levels[i - 1],
                    source,
                    dest,
                    base * i as f32,
                    0.0,
                    slot,
                );
                slot = (slot + 1).min(15);
            }
            for i in (1..n).rev() {
                let dest = Self::level_dim((qw, qh), i - 1);
                let target = if i == 1 { &src_q } else { &blur_levels[i - 2] };
                self.kawase_pass(
                    device,
                    queue,
                    encoder,
                    target,
                    &blur_levels[i - 1],
                    dest,
                    base * i as f32 * 0.6,
                    1.0,
                    slot,
                );
                slot = (slot + 1).min(15);
            }
        }

        // 3) Frost bind group over the final blurred texture.
        self.frost_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Backdrop Frost Bind Group"),
            layout: &self.frost_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_of(&src_q)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.frost_globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view_of(&prev_tex)),
                },
            ],
        }));
    }
}

fn wallpaper_cache_path(path: &std::path::Path, meta: &std::fs::Metadata) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    meta.modified().ok()?.hash(&mut hasher);
    let dir = crate::settings::settings_path()
        .parent()?
        .join("wallpaper-cache");
    Some(dir.join(format!("{:016x}.jpg", hasher.finish())))
}

fn decode_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    // Reject decompression bombs up front (header-only dimension
    // check) before allocating the full bitmap.
    let dims_reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (dw, dh) = dims_reader.into_dimensions().ok()?;
    if dw == 0 || dh == 0 || dw > 16384 || dh > 16384 || (dw as u64) * (dh as u64) > 80_000_000 {
        return None;
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let decoded = reader.decode().ok()?;
    const MAX_DIM: u32 = 1024;
    // Nearest-neighbour downscale: the backdrop is heavily blurred
    // at quarter resolution, so quality beyond this is invisible
    // (and Triangle resize of a 27MP bitmap in debug took seconds).
    let image = if decoded.width() > MAX_DIM || decoded.height() > MAX_DIM {
        decoded
            .resize(MAX_DIM, MAX_DIM, image::imageops::FilterType::Nearest)
            .to_rgba8()
    } else {
        decoded.to_rgba8()
    };
    let (width, height) = (image.width(), image.height());
    Some((image.into_raw(), width, height))
}

fn write_wallpaper_cache(path: &PathBuf, decoded: &(Vec<u8>, u32, u32)) {
    let (raw, w, h) = decoded;
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let Some(cp) = wallpaper_cache_path(path, &meta) else {
        return;
    };
    let Some(parent) = cp.parent() else {
        return;
    };
    let _ = std::fs::create_dir_all(parent);
    let Some(img) = image::RgbaImage::from_raw(*w, *h, raw.clone()) else {
        return;
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85);
    if encoder
        .encode_image(&image::DynamicImage::ImageRgba8(img))
        .is_ok()
    {
        let _ = std::fs::write(&cp, &buf);
        prune_wallpaper_cache(parent);
    }
}

/// Bounds the on-disk wallpaper cache to the 32 most recently
/// written entries (each ≤1024px JPEG); without this, cycling
/// wallpapers accumulates files forever.
fn prune_wallpaper_cache(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let mtime = std::fs::metadata(&p).ok()?.modified().ok()?;
            Some((mtime, p))
        })
        .collect();
    files.sort_by_key(|(t, _)| *t);
    let excess = files.len().saturating_sub(32);
    for (_, p) in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(p);
    }
}

fn decode_wallpaper_file(path: &PathBuf) -> Option<(Vec<u8>, u32, u32)> {
    let meta = std::fs::metadata(path).ok();
    let cache_path = meta.as_ref().and_then(|m| wallpaper_cache_path(path, m));
    // Fast path: previously decoded + downscaled cache (<=1024px).
    if let Some(cp) = &cache_path
        && let Ok(bytes) = std::fs::read(cp)
        && let Some(decoded) = decode_rgba(&bytes)
    {
        return Some(decoded);
    }
    // Bounded read: dimension guards in decode_rgba run only
    // after the whole file is in memory, so cap the read itself
    // (a FIFO/device or multi-GB file would otherwise allocate
    // unboundedly on the decode thread).
    const MAX_WALLPAPER_BYTES: u64 = 128 * 1024 * 1024;
    if meta.as_ref().map(|m| m.len()).unwrap_or(0) > MAX_WALLPAPER_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    {
        use std::io::Read;
        let mut file = std::fs::File::open(path).ok()?;
        file.by_ref()
            .take(MAX_WALLPAPER_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
    }
    if bytes.len() as u64 > MAX_WALLPAPER_BYTES {
        return None;
    }
    decode_rgba(&bytes)
}
