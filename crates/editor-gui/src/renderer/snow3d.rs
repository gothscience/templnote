//! Trial 3D snow theme: a perspective snowfall volume in front of
//! the UI, a lit 3D snowbank terrain that accumulates along the
//! bottom edge, and icicles hanging under the toolbar. Rendered in
//! its own pass (with depth) after the 2D scene blit + caret.
//! Entirely self-contained so it can be removed in one piece:
//! `Renderer` holds one `SnowTheme` and calls `update`/`draw`.

/// Status bar height: the snowbank rests on top of it.
const STATUS_H_PX: f32 = 26.0;
/// Topbar height: all snow animation stays below it (and above
/// the status bar), i.e. inside the content band.
const BAND_TOP_PX: f32 = 40.0;
/// Above this pile height (px) melt accelerates.
const MELT_ABOVE_PX: f32 = 28.0;
/// Absolute snowbank height cap (px above the status bar).
const BANK_MAX_H_PX: f32 = 46.0;
/// Terrain depth rows: (z, height factor) front → back.
const BANK_ROWS: [(f32, f32); 7] = [
    (-4.0, 1.0),
    (-5.0, 0.95),
    (-6.2, 0.88),
    (-7.4, 0.78),
    (-8.5, 0.64),
    (-9.4, 0.45),
    (-10.0, 0.22),
];
const MAX_COLS: usize = 300;
const BANK_VERTS: usize = MAX_COLS * BANK_ROWS.len();
const BANK_INDICES: usize = (MAX_COLS - 1) * (BANK_ROWS.len() - 1) * 6;
const MAX_FLAKES: usize = 1400;
const MAX_ICICLE_VERTS: usize = 2048;
const MAX_ICICLE_INDICES: usize = 4096;
const MAX_GARLAND_VERTS: usize = 8192;
const MAX_GARLAND_INDICES: usize = 16384;
const MAX_FROST_VERTS: usize = 4096;
const MAX_STREAK_VERTS: usize = 512;
const MAX_CRYSTAL_VERTS: usize = 4096;
const MAX_SHADOW_VERTS: usize = 2048;

/// UI plane depth: 100 logical px == 1 world unit there.
const UI_DEPTH: f32 = 10.0;

const LIT_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    cam_right: vec3<f32>,
    _p0: f32,
    cam_up: vec3<f32>,
    time: f32,
}
@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
}
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) depth: f32,
}
@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    var pos = in.pos;
    // Garland bulbs sway gently on their stems (the wire stays
    // anchored); CPU halos apply the identical sway.
    if (in.color.r > 1.5) {
        pos.x += sin(u.time * 1.7 + in.pos.x * 18.0 + in.pos.y * 9.0) * 0.025;
        pos.z += cos(u.time * 1.3 + in.pos.x * 14.0) * 0.02;
    }
    let clip = u.view_proj * vec4<f32>(pos, 1.0);
    out.clip = clip;
    out.world = pos;
    out.normal = in.normal;
    out.color = in.color;
    out.depth = clip.w;
    return out;
}
fn hash12(p: vec2<f32>) -> f32 {
    let h = sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453;
    return fract(h);
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    let l = normalize(vec3<f32>(-0.35, 0.75, 0.55));
    let v = normalize(-in.world); // fixed camera at the origin
    // Animated wind ripples on up-facing snow: travelling waves
    // perturb the normal so specular/glints shimmer across the bank.
    let up = max(n.y, 0.0);
    let rip1 = sin(in.world.x * 13.0 + u.time * 0.8 + sin(in.world.z * 9.0) * 1.5);
    let rip2 = sin(in.world.x * 23.0 - u.time * 0.45 + in.world.z * 17.0);
    n = normalize(n + vec3<f32>(rip1 * 0.14, 0.0, rip2 * 0.12) * up);
    // Wrap lighting: fake subsurface scattering so shadow sides
    // of snow/ice stay luminous instead of going dark grey.
    let wrap = clamp((dot(n, l) + 0.65) / 1.65, 0.0, 1.0);
    var col = in.color.rgb * (0.52 + 0.85 * wrap);
    // Sky tint from above: upper-facing snow reads brighter.
    col += vec3<f32>(0.10, 0.13, 0.19) * max(n.y, 0.0);
    // Blinn specular sheen (ice sparkle streaks).
    let h = normalize(l + v);
    let spec = pow(max(dot(n, h), 0.0), 48.0) * 0.55;
    col += vec3<f32>(spec);
    // Fresnel rim: edges catch sky light.
    let fres = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    col += vec3<f32>(0.30, 0.38, 0.50) * fres;
    // Micro surface variation on up-facing snow.
    let nz = hash12(floor(in.world.xz * 22.0)) * 0.6
        + hash12(floor(in.world.xz * 65.0)) * 0.4;
    col *= 1.0 + (nz - 0.5) * 0.22 * max(n.y, 0.0);
    col *= 1.0 + (rip1 * 0.05 + rip2 * 0.03) * up;
    // Twinkling snow glints (denser + brighter).
    let cell = floor(in.world.xz * 80.0) + floor(u.time * 2.0) * 7.13;
    let glint = step(0.972, hash12(cell)) * 0.85 * (0.35 + 0.65 * wrap);
    col += vec3<f32>(glint);
    // HDR-bright vertex colours (r > 1.5) are emissive bulbs:
    // they pulse gently with a white-hot core facing the camera.
    if (in.color.r > 1.5) {
        let core = pow(max(dot(n, v), 0.0), 2.0);
        col = in.color.rgb * (0.85 + 0.30 * sin(u.time * 3.0 + in.world.x * 36.0))
            + vec3<f32>(0.35 * core);
    }
    let fog = smoothstep(9.0, 16.0, in.depth) * 0.35;
    col = mix(col, vec3<f32>(0.22, 0.24, 0.28), fog);
    return vec4<f32>(col, in.color.a);
}
"#;

const FLAKE_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    cam_right: vec3<f32>,
    _p0: f32,
    cam_up: vec3<f32>,
    time: f32,
}
@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) seed: f32,
    @location(3) depth: f32,
}
@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @location(0) ipos: vec3<f32>,
    @location(1) size: f32,
    @location(2) alpha: f32,
    @location(3) seed: f32,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vid];
    let world = ipos + (u.cam_right * corner.x + u.cam_up * corner.y) * size * 0.5;
    let clip = u.view_proj * vec4<f32>(world, 1.0);
    var out: VsOut;
    out.clip = clip;
    out.local = corner;
    out.alpha = alpha;
    out.seed = seed;
    out.depth = clip.w;
    return out;
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Tumbling rotation (each flake spins at its own rate).
    let rot = in.seed * 7.0 + u.time * (0.25 + fract(in.seed * 0.61) * 0.8);
    let s_rot = sin(rot);
    let c_rot = cos(rot);
    let local = vec2<f32>(
        in.local.x * c_rot - in.local.y * s_rot,
        in.local.x * s_rot + in.local.y * c_rot,
    );
    let r = length(local);
    if r > 1.0 {
        discard;
    }
    // Depth of field: focus band ~7-11 units; nearer flakes blur
    // wider and dimmer like an out-of-focus foreground.
    let blur = 1.0 - smoothstep(3.0, 7.0, in.depth);
    let soft = smoothstep(1.0, mix(0.25, 0.05, blur), r);
    let ang = atan2(local.y, local.x);
    let arms_mix = fract(in.seed * 0.37);
    let arms = pow(abs(sin(ang * 3.0 + in.seed)), 6.0)
        * smoothstep(1.0, 0.2, r) * mix(0.15, 0.5, arms_mix);
    let core = (smoothstep(0.55, 0.0, r) * 0.55 + smoothstep(0.18, 0.0, r) * 0.7)
        * (1.0 - blur * 0.55);
    let twinkle = 0.88 + 0.22 * sin(u.time * 2.0 + in.seed * 17.0);
    var a = (soft * 0.5 + core + arms) * in.alpha * twinkle;
    a *= 1.0 - smoothstep(9.0, 15.0, in.depth) * 0.35;
    a *= 1.0 - blur * 0.45;
    return vec4<f32>(vec3<f32>(1.08, 1.12, 1.18), a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    cam_right: [f32; 3],
    _p0: f32,
    cam_up: [f32; 3],
    time: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LitVertex {
    pos: [f32; 3],
    normal: [f32; 3],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FlakeInstance {
    pos: [f32; 3],
    size: f32,
    alpha: f32,
    seed: f32,
    _pad: f32,
}

struct Flake {
    x: f32,
    y: f32,
    z: f32,
    fall: f32,
    phase: f32,
    px_size: f32,
    seed: f32,
}

/// Tiny deterministic RNG (xorshift64) so snowfall doesn't depend on
/// another crate.
#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 11) as f32 / (1u64 << 53) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.next() * (hi - lo)
    }
}

/// A droplet falling from an icicle tip, or a splash shard after it
/// lands in the snowbank. Logical px coordinates.
struct Drop {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
    max_life: f32,
    splash: bool,
    size_px: f32,
}

/// A wind-gust streak particle (logical px).
struct Streak {
    x: f32,
    y: f32,
    vx: f32,
    life: f32,
    max_life: f32,
    len: f32,
    z: f32,
}

type IcicleMesh = (Vec<LitVertex>, Vec<u32>, Vec<(f32, f32)>);
type Bulb = (f32, f32, f32, f32);
type GarlandMesh = (Vec<LitVertex>, Vec<u32>, Vec<Bulb>);

pub struct SnowTheme {
    enabled: bool,
    time: f32,
    rng: Rng,
    flakes: Vec<Flake>,
    /// Snowbank heights in logical px per column.
    heights: Vec<f32>,
    cols: usize,
    indexed_cols: usize,
    /// (lw, lh) bits the uploaded bank mesh was built for.
    bank_dims: (u32, u32),
    icicle_built_width: f32,
    icicle_index_count: u32,
    pending_icicles: Option<IcicleMesh>,
    /// Icicle tips in logical px (drip spawn points).
    icicle_tips: Vec<(f32, f32)>,
    /// Garland bulb world positions + twinkle phase (halo sprites).
    bulbs: Vec<Bulb>,
    garland_index_count: u32,
    pending_garland: Option<(Vec<LitVertex>, Vec<u32>)>,
    decor_built_height: f32,
    crystal_count: u32,
    shadow_count: u32,
    pending_shadow: Option<Vec<LitVertex>>,
    frost_count: u32,
    streak_count: u32,
    drops: Vec<Drop>,
    streaks: Vec<Streak>,
    drip_timer: f32,
    gust_start: f32,
    gust_next: f32,
    streak_acc: f32,
    flake_count: u32,
    // Reused per-frame scratch buffers (avoid alloc churn at 60fps).
    scratch_instances: Vec<FlakeInstance>,
    scratch_crystals: Vec<LitVertex>,
    scratch_frost: Vec<LitVertex>,
    bank_pos: Vec<[f32; 3]>,
    bank_colors: Vec<[f32; 4]>,
    bank_verts: Vec<LitVertex>,
    lit_pipeline: wgpu::RenderPipeline,
    flake_pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    bank_vertex_buffer: wgpu::Buffer,
    bank_index_buffer: wgpu::Buffer,
    flake_buffer: wgpu::Buffer,
    icicle_vertex_buffer: wgpu::Buffer,
    icicle_index_buffer: wgpu::Buffer,
    garland_vertex_buffer: wgpu::Buffer,
    garland_index_buffer: wgpu::Buffer,
    frost_vertex_buffer: wgpu::Buffer,
    streak_vertex_buffer: wgpu::Buffer,
    crystal_vertex_buffer: wgpu::Buffer,
    shadow_vertex_buffer: wgpu::Buffer,
}

fn spawn_flake(rng: &mut Rng, lw: f32, lh: f32, scatter: bool) -> Flake {
    let z = -rng.range(3.2, 9.8);
    let d = -z / UI_DEPTH;
    let hw = (lw / 200.0) * d * 1.12;
    // Spawn inside the content band (below topbar, above status bar).
    let top_y = (lh / 2.0 - BAND_TOP_PX) / 100.0 * d;
    let bot_y = (lh / 2.0 - (lh - STATUS_H_PX)) / 100.0 * d;
    let y = if scatter {
        rng.range(bot_y, top_y)
    } else {
        top_y - rng.range(0.0, 0.25)
    };
    Flake {
        x: rng.range(-hw, hw),
        y,
        z,
        fall: rng.range(0.45, 0.95),
        phase: rng.range(0.0, std::f32::consts::TAU),
        px_size: rng.range(3.0, 8.0),
        seed: rng.range(0.0, 10.0),
    }
}

fn bank_row_factor_at(z: f32) -> f32 {
    for (rz, f) in BANK_ROWS {
        if (z - rz).abs() < 0.01 {
            return f;
        }
    }
    for w in BANK_ROWS.windows(2) {
        let (z0, f0) = w[0];
        let (z1, f1) = w[1];
        if z <= z0 && z >= z1 {
            let t = (z - z0) / (z1 - z0);
            return f0 + (f1 - f0) * t;
        }
    }
    1.0
}

fn lit_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<LitVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 12,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    }
}

fn make_uniform_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Snow3D Uniform Layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn depth_state(write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth24Plus,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::Less),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

fn empty_buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

impl SnowTheme {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = make_uniform_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Snow3D Pipeline Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let lit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Snow3D Lit Shader"),
            source: wgpu::ShaderSource::Wgsl(LIT_SHADER.into()),
        });
        let lit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Snow3D Lit Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &lit_shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(lit_vertex_layout())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(depth_state(true)),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &lit_shader,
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

        let flake_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Snow3D Flake Shader"),
            source: wgpu::ShaderSource::Wgsl(FLAKE_SHADER.into()),
        });
        let flake_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<FlakeInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 20,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };
        let flake_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Snow3D Flake Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &flake_shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(flake_layout)],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(depth_state(false)),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &flake_shader,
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

        let uniform_buffer = empty_buffer(
            device,
            "Snow3D Uniforms",
            std::mem::size_of::<Uniforms>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Snow3D Bind Group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        Self {
            enabled: false,
            time: 0.0,
            rng: Rng(0x9e37_79b9_7f4a_7c15),
            flakes: Vec::new(),
            heights: Vec::new(),
            cols: 0,
            indexed_cols: 0,
            bank_dims: (0, 0),
            icicle_built_width: -1.0,
            icicle_index_count: 0,
            pending_icicles: None,
            icicle_tips: Vec::new(),
            bulbs: Vec::new(),
            garland_index_count: 0,
            pending_garland: None,
            decor_built_height: -1.0,
            crystal_count: 0,
            shadow_count: 0,
            pending_shadow: None,
            frost_count: 0,
            streak_count: 0,
            drops: Vec::new(),
            streaks: Vec::new(),
            drip_timer: 0.8,
            gust_start: -1.0,
            gust_next: 4.0,
            streak_acc: 0.0,
            flake_count: 0,
            scratch_instances: Vec::new(),
            scratch_crystals: Vec::new(),
            scratch_frost: Vec::new(),
            bank_pos: Vec::new(),
            bank_colors: Vec::new(),
            bank_verts: Vec::new(),
            lit_pipeline,
            flake_pipeline,
            bind_group,
            uniform_buffer,
            bank_vertex_buffer: empty_buffer(
                device,
                "Snow3D Bank Vertices",
                (BANK_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            bank_index_buffer: empty_buffer(
                device,
                "Snow3D Bank Indices",
                (BANK_INDICES * std::mem::size_of::<u32>()) as u64,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            ),
            flake_buffer: empty_buffer(
                device,
                "Snow3D Flakes",
                (MAX_FLAKES * std::mem::size_of::<FlakeInstance>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            icicle_vertex_buffer: empty_buffer(
                device,
                "Snow3D Icicle Vertices",
                (MAX_ICICLE_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            icicle_index_buffer: empty_buffer(
                device,
                "Snow3D Icicle Indices",
                (MAX_ICICLE_INDICES * std::mem::size_of::<u32>()) as u64,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            ),
            garland_vertex_buffer: empty_buffer(
                device,
                "Snow3D Garland Vertices",
                (MAX_GARLAND_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            garland_index_buffer: empty_buffer(
                device,
                "Snow3D Garland Indices",
                (MAX_GARLAND_INDICES * std::mem::size_of::<u32>()) as u64,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            ),
            frost_vertex_buffer: empty_buffer(
                device,
                "Snow3D Frost Vertices",
                (MAX_FROST_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            streak_vertex_buffer: empty_buffer(
                device,
                "Snow3D Streak Vertices",
                (MAX_STREAK_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            crystal_vertex_buffer: empty_buffer(
                device,
                "Snow3D Crystal Vertices",
                (MAX_CRYSTAL_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            shadow_vertex_buffer: empty_buffer(
                device,
                "Snow3D Shadow Vertices",
                (MAX_SHADOW_VERTS * std::mem::size_of::<LitVertex>()) as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
        }
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    pub fn active(&self) -> bool {
        self.enabled
    }

    fn wx(&self, lw: f32, px: f32, z: f32) -> f32 {
        (px - lw / 2.0) / 100.0 * ((-z) / UI_DEPTH)
    }
    fn wy(&self, lh: f32, py: f32, z: f32) -> f32 {
        (lh / 2.0 - py) / 100.0 * ((-z) / UI_DEPTH)
    }

    /// Baseline drift profile (px) for a column: deeper in the
    /// corners and against the panel dividers.
    fn baseline(&self, px: f32, lw: f32, left_edge: Option<f32>, right_edge: Option<f32>) -> f32 {
        let edge = px.min(lw - px).max(0.0);
        let mut base = 10.0 + 22.0 * (-edge / 80.0).exp();
        if let Some(ex) = left_edge {
            base += 8.0 * (-(px - ex).abs() / 22.0).exp();
        }
        if let Some(rx) = right_edge {
            base += 8.0 * (-(px - rx).abs() / 22.0).exp();
        }
        base
    }

    fn ensure_layout(&mut self, lw: f32, lh: f32) {
        let cols = ((lw / 5.0) as usize).clamp(90, MAX_COLS);
        if cols != self.cols {
            let old_heights = std::mem::take(&mut self.heights);
            let old_cols = self.cols.max(1);
            self.heights = (0..cols)
                .map(|c| {
                    let px = (c as f32 + 0.5) / cols as f32;
                    let oc = ((px * old_cols as f32) as usize).min(old_cols - 1);
                    old_heights.get(oc).copied().unwrap_or_else(|| {
                        let edge_px = (px * lw).min(lw - px * lw).max(0.0);
                        10.0 + 18.0 * (-edge_px / 80.0).exp()
                    })
                })
                .collect();
            if self.heights.is_empty() {
                self.heights = vec![14.0; cols];
            }
            self.cols = cols;
        }
        let target_flakes = ((lw * lh / 1600.0) as usize).clamp(320, MAX_FLAKES);
        if self.flakes.len() != target_flakes {
            self.flakes.clear();
            for _ in 0..target_flakes {
                let f = spawn_flake(&mut self.rng, lw, lh, true);
                self.flakes.push(f);
            }
        }
        if (lw - self.icicle_built_width).abs() > 4.0 || (lh - self.decor_built_height).abs() > 4.0
        {
            self.icicle_built_width = lw;
            self.decor_built_height = lh;
            self.rebuild_icicles(lw, lh);
        }
    }

    fn rebuild_icicles(&mut self, lw: f32, lh: f32) {
        // Mesh data is built here and uploaded in `update` via the
        // pending slots (build now, store pending, upload later).
        let (verts, indices, tips) = build_icicles(lw, lh);
        self.pending_icicles = Some((verts, indices, tips));
        let (gverts, gindices, bulbs) = build_garland(lw, lh);
        self.pending_garland = Some((gverts, gindices));
        self.bulbs = bulbs;
        self.pending_shadow = Some(build_shadow(lw, lh));
    }

    /// Advances the simulation. `left_edge`/`right_edge` are the
    /// logical x of the panel dividers (if panels open), used for
    /// drift baselines. `scroll_delta` (px this frame) gusts flakes.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        dt: f32,
        lw: f32,
        lh: f32,
        left_edge: Option<f32>,
        right_edge: Option<f32>,
        scroll_delta: f32,
    ) {
        if lw <= 10.0 || lh <= 10.0 || dt <= 0.0 {
            return;
        }
        self.time += dt;
        self.ensure_layout(lw, lh);
        let dt = dt.min(0.05);

        // The camera is fixed: the snow view never follows the
        // pointer (only snowfall/accumulation animate).

        // --- snowbank relaxation toward baseline + avalanche ---
        let cols = self.cols;
        let relax = 1.0 - (-dt * 0.03).exp();
        for c in 0..cols {
            let px = (c as f32 + 0.5) * lw / cols as f32;
            let base = self.baseline(px, lw, left_edge, right_edge);
            self.heights[c] += (base - self.heights[c]) * relax;
            // Melt accelerates above the cap threshold so the
            // snowbank never grows beyond a certain height.
            if self.heights[c] > MELT_ABOVE_PX {
                self.heights[c] -= (self.heights[c] - MELT_ABOVE_PX) * dt * 0.35;
            }
            self.heights[c] = self.heights[c].clamp(0.0, BANK_MAX_H_PX);
        }
        for _ in 0..2 {
            for c in 1..cols {
                let diff = self.heights[c] - self.heights[c - 1];
                let max_diff = 1.7;
                if diff.abs() > max_diff {
                    let move_amt = (diff.abs() - max_diff) * 0.5 * diff.signum();
                    self.heights[c] -= move_amt;
                    self.heights[c - 1] += move_amt;
                }
            }
        }

        // --- periodic gust fronts (streaks + flake blast) ---
        if self.gust_start < 0.0 && self.time >= self.gust_next {
            self.gust_start = self.time;
        }
        let gust_strength = if self.gust_start >= 0.0 {
            let prog = (self.time - self.gust_start) / 1.6;
            if prog >= 1.0 {
                self.gust_start = -1.0;
                self.gust_next = self.time + self.rng.range(6.0, 14.0);
                0.0
            } else {
                (prog * std::f32::consts::PI).sin()
            }
        } else {
            0.0
        };
        self.streak_acc += dt * 46.0 * gust_strength;
        while self.streak_acc >= 1.0 {
            self.streak_acc -= 1.0;
            if self.streaks.len() < 56 {
                self.streaks.push(Streak {
                    x: -50.0,
                    y: self.rng.range(
                        BAND_TOP_PX + 6.0,
                        (lh - STATUS_H_PX - 8.0).max(BAND_TOP_PX + 16.0),
                    ),
                    vx: self.rng.range(620.0, 980.0),
                    life: 0.7,
                    max_life: 0.7,
                    len: self.rng.range(42.0, 95.0),
                    z: -self.rng.range(5.5, 9.5),
                });
            }
        }
        self.streaks.retain_mut(|st| {
            st.x += st.vx * dt;
            st.life -= dt;
            st.life > 0.0 && st.x - st.len < lw + 60.0
        });

        // --- flakes ---
        let gust_x = (0.12 * (self.time * 0.4).sin()
            + (scroll_delta / dt.max(0.001)) * 0.0012
            + gust_strength * 1.7)
            .clamp(-2.2, 2.8);
        let mut instances: Vec<FlakeInstance> = std::mem::take(&mut self.scratch_instances);
        instances.clear();
        let mut crystals: Vec<LitVertex> = std::mem::take(&mut self.scratch_crystals);
        crystals.clear();
        for flake in &mut self.flakes {
            let sway = (self.time * 1.3 + flake.phase).sin() * 0.22;
            flake.x += (sway + gust_x) * dt;
            flake.y -= flake.fall * dt;
            let dscale = (-flake.z) / UI_DEPTH;
            let px = flake.x / dscale * 100.0 + lw / 2.0;
            let factor = bank_row_factor_at(flake.z);
            let col = (((px / lw).clamp(0.0, 0.999)) * cols as f32) as usize;
            let height_px = self.heights[col] * factor;
            let surface_py = (lh - STATUS_H_PX) - height_px;
            let surface_y = (lh / 2.0 - surface_py) / 100.0 * dscale;
            if flake.y <= surface_y && px >= 0.0 && px <= lw {
                // Landed: feed the pile (small px-equivalent bump).
                self.heights[col] = (self.heights[col] + flake.px_size * 0.22).min(BANK_MAX_H_PX);
                let spawned = spawn_flake(&mut self.rng, lw, lh, false);
                *flake = spawned;
            } else if flake.y < (lh / 2.0 - (lh + 60.0)) / 100.0 * dscale
                || px < -60.0
                || px > lw + 60.0
            {
                let spawned = spawn_flake(&mut self.rng, lw, lh, false);
                *flake = spawned;
            }
            let d = -flake.z;
            let tumble = 1.0 + 0.18 * (self.time * 2.7 + flake.phase * 3.0).sin();
            let world_size = (flake.px_size / 100.0) * (d / UI_DEPTH) * tumble;
            let alpha = (1.0 - (d - 3.2) / 7.6).clamp(0.35, 0.95);
            if flake.z > -5.5 && crystals.len() + 24 <= MAX_CRYSTAL_VERTS {
                // Near flakes: true tumbling 3D crystals.
                push_octahedron(
                    &mut crystals,
                    [flake.x, flake.y, flake.z],
                    world_size,
                    self.time * flake.fall * 2.0 + flake.phase,
                    self.time * flake.fall * 1.3 + flake.seed,
                    alpha,
                );
            } else {
                instances.push(FlakeInstance {
                    pos: [flake.x, flake.y, flake.z],
                    size: world_size,
                    alpha,
                    seed: flake.seed,
                    _pad: 0.0,
                });
            }
        }
        // --- icicle drips + splashes + garland halos (flake pass) ---
        self.drip_timer -= dt;
        if self.drip_timer <= 0.0 {
            self.drip_timer = self.rng.range(0.35, 1.25);
            if !self.icicle_tips.is_empty() {
                let idx = ((self.rng.next() * self.icicle_tips.len() as f32) as usize)
                    .min(self.icicle_tips.len() - 1);
                let (tx, ty) = self.icicle_tips[idx];
                self.drops.push(Drop {
                    x: tx,
                    y: ty,
                    vx: 0.0,
                    vy: 12.0,
                    life: 4.0,
                    max_life: 4.0,
                    splash: false,
                    size_px: 5.0,
                });
            }
        }
        {
            let mut rng = self.rng;
            let mut spawned: Vec<Drop> = Vec::new();
            let cols = self.cols.max(1);
            self.drops.retain_mut(|d| {
                d.vy += 1500.0 * dt;
                d.x += d.vx * dt;
                d.y += d.vy * dt;
                if d.splash {
                    d.life -= dt;
                    return d.life > 0.0;
                }
                let col = (((d.x / lw).clamp(0.0, 0.999)) * cols as f32) as usize;
                let surface_py = (lh - STATUS_H_PX) - self.heights[col.min(cols - 1)];
                if d.y >= surface_py {
                    self.heights[col.min(cols - 1)] =
                        (self.heights[col.min(cols - 1)] + 0.7).min(BANK_MAX_H_PX);
                    for _ in 0..5 {
                        spawned.push(Drop {
                            x: d.x,
                            y: surface_py,
                            vx: rng.range(-70.0, 70.0),
                            vy: rng.range(-170.0, -50.0),
                            life: 0.32,
                            max_life: 0.32,
                            splash: true,
                            size_px: 2.6,
                        });
                    }
                    return false;
                }
                true
            });
            self.rng = rng;
            self.drops.extend(spawned);
            if self.drops.len() > 90 {
                self.drops.truncate(90);
            }
        }
        for d in &self.drops {
            let z = -9.55f32;
            let scale = (-z) / UI_DEPTH;
            let alpha = if d.splash {
                (d.life / d.max_life).clamp(0.0, 1.0) * 0.9
            } else {
                0.95
            };
            instances.push(FlakeInstance {
                pos: [
                    (d.x - lw / 2.0) / 100.0 * scale,
                    (lh / 2.0 - d.y) / 100.0 * scale,
                    z,
                ],
                size: (d.size_px / 100.0) * scale * (1.0 + (d.vy * 0.0004).clamp(0.0, 0.6)),
                alpha,
                seed: d.x * 0.013,
                _pad: 0.0,
            });
        }
        for (bx, by, bz, phase) in &self.bulbs {
            let scale = (-bz) / UI_DEPTH;
            // Identical sway to the lit-shader bulb displacement.
            let sway_x = (self.time * 1.7 + bx * 18.0 + by * 9.0).sin() * 0.025;
            let sway_z = (self.time * 1.3 + bx * 14.0).cos() * 0.02;
            let pulse = 0.5 + 0.5 * (self.time * 2.4 + phase).sin();
            instances.push(FlakeInstance {
                pos: [*bx + sway_x, *by, *bz + sway_z],
                size: (40.0 / 100.0) * scale,
                alpha: 0.17 + 0.10 * pulse,
                seed: *phase,
                _pad: 0.0,
            });
            // Wide, faint outer glow (cheap bloom feel).
            instances.push(FlakeInstance {
                pos: [*bx + sway_x, *by, *bz + sway_z],
                size: (95.0 / 100.0) * scale,
                alpha: 0.05 + 0.03 * pulse,
                seed: *phase,
                _pad: 0.0,
            });
        }

        // --- upload bank mesh (only when the size changed;
        // the mesh is static per size, rebuilding + re-uploading
        // it every frame was pure churn) ---
        let dims = (lw.to_bits(), lh.to_bits());
        if self.bank_dims != dims {
            self.bank_dims = dims;
            let verts = self.build_bank_vertices(lw, lh);
            if verts.len() <= BANK_VERTS {
                queue.write_buffer(&self.bank_vertex_buffer, 0, bytemuck::cast_slice(&verts));
            }
            self.bank_verts = verts;
        }
        if self.indexed_cols != cols {
            self.indexed_cols = cols;
            let indices = build_bank_indices(cols, BANK_ROWS.len());
            queue.write_buffer(&self.bank_index_buffer, 0, bytemuck::cast_slice(&indices));
        }
        // --- upload icicles if rebuilt ---
        if let Some((verts, indices, tips)) = self.pending_icicles.take()
            && verts.len() <= MAX_ICICLE_VERTS
            && indices.len() <= MAX_ICICLE_INDICES
        {
            queue.write_buffer(&self.icicle_vertex_buffer, 0, bytemuck::cast_slice(&verts));
            queue.write_buffer(&self.icicle_index_buffer, 0, bytemuck::cast_slice(&indices));
            self.icicle_index_count = indices.len() as u32;
            self.icicle_tips = tips;
        }
        if let Some((verts, indices)) = self.pending_garland.take()
            && verts.len() <= MAX_GARLAND_VERTS
            && indices.len() <= MAX_GARLAND_INDICES
        {
            queue.write_buffer(&self.garland_vertex_buffer, 0, bytemuck::cast_slice(&verts));
            queue.write_buffer(
                &self.garland_index_buffer,
                0,
                bytemuck::cast_slice(&indices),
            );
            self.garland_index_count = indices.len() as u32;
        }
        // --- frost fans + gust streaks (rebuilt per frame) ---
        let frost_verts = self.build_frost_vertices(lw, lh);
        if frost_verts.len() <= MAX_FROST_VERTS {
            queue.write_buffer(
                &self.frost_vertex_buffer,
                0,
                bytemuck::cast_slice(&frost_verts),
            );
            self.frost_count = frost_verts.len() as u32;
        }
        self.scratch_frost = frost_verts;
        let streak_verts = self.build_streak_vertices(lw, lh);
        if streak_verts.len() <= MAX_STREAK_VERTS {
            queue.write_buffer(
                &self.streak_vertex_buffer,
                0,
                bytemuck::cast_slice(&streak_verts),
            );
            self.streak_count = streak_verts.len() as u32;
        }
        self.scratch_crystals = crystals;
        if self.crystal_count > 0 || !self.scratch_crystals.is_empty() {
            let crystals = &self.scratch_crystals;
            if crystals.len() <= MAX_CRYSTAL_VERTS {
                queue.write_buffer(
                    &self.crystal_vertex_buffer,
                    0,
                    bytemuck::cast_slice(crystals),
                );
                self.crystal_count = crystals.len() as u32;
            }
        }
        if let Some(verts) = self.pending_shadow.take()
            && verts.len() <= MAX_SHADOW_VERTS
        {
            queue.write_buffer(&self.shadow_vertex_buffer, 0, bytemuck::cast_slice(&verts));
            self.shadow_count = verts.len() as u32;
        }
        // --- upload flakes + uniforms ---
        instances.truncate(MAX_FLAKES);
        queue.write_buffer(&self.flake_buffer, 0, bytemuck::cast_slice(&instances));
        self.flake_count = instances.len() as u32;
        self.scratch_instances = instances;
        let uniforms = self.make_uniforms(lw, lh);
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    }

    fn build_bank_vertices(&mut self, lw: f32, lh: f32) -> Vec<LitVertex> {
        let cols = self.cols;
        let rows = BANK_ROWS.len();
        let mut positions: Vec<[f32; 3]> = std::mem::take(&mut self.bank_pos);
        let mut colors: Vec<[f32; 4]> = std::mem::take(&mut self.bank_colors);
        positions.clear();
        colors.clear();
        positions.resize(cols * rows, [0.0; 3]);
        colors.resize(cols * rows, [0.0; 4]);
        for (r, (z, factor)) in BANK_ROWS.iter().enumerate() {
            for c in 0..cols {
                let u = c as f32 / (cols - 1) as f32;
                let px = -28.0 + (lw + 56.0) * u;
                let wx = self.wx(lw, px, *z);
                let lump = ((c as f32 * 1.7 + r as f32 * 2.3).sin()) * 0.6;
                let py = (lh - STATUS_H_PX) - (self.heights[c] * factor + lump * factor);
                let wy = self.wy(lh, py, *z);
                positions[r * cols + c] = [wx, wy, *z];
                let front = *factor;
                let h_tint = (self.heights[c] / BANK_MAX_H_PX).clamp(0.0, 1.0);
                let grain = ((c as f32 * 12.9898 + r as f32 * 78.233).sin() * 43758.55).fract();
                let g = 0.94 + 0.12 * grain;
                let cr = (0.68 + 0.32 * front + 0.05 * h_tint) * g;
                let cg = (0.76 + 0.26 * front + 0.04 * h_tint) * g;
                let cb = (0.88 + 0.17 * front) * g;
                colors[r * cols + c] = [cr.min(1.0), cg.min(1.03), cb.min(1.06), 1.0];
            }
        }
        let mut verts = std::mem::take(&mut self.bank_verts);
        verts.clear();
        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                let cx0 = positions[r * cols + c.saturating_sub(1)];
                let cx1 = positions[r * cols + (c + 1).min(cols - 1)];
                let rz0 = positions[r.saturating_sub(1) * cols + c];
                let rz1 = positions[(r + 1).min(rows - 1) * cols + c];
                let tx = sub3(cx1, cx0);
                let tz = sub3(rz1, rz0);
                let n = normalize3(cross3(tx, tz));
                let n = if n[1] < 0.0 { [-n[0], -n[1], -n[2]] } else { n };
                let mut color = colors[idx];
                let blue_amt = (1.0 - n[1].clamp(0.0, 1.0)) * 0.45;
                color[0] = color[0] * (1.0 - blue_amt) + 0.55 * blue_amt;
                color[1] = color[1] * (1.0 - blue_amt) + 0.68 * blue_amt;
                color[2] = color[2] * (1.0 - blue_amt) + 0.95 * blue_amt;
                // Contact shading: valleys darker, crests brighter.
                let h_l = self.heights[c.saturating_sub(1)];
                let h_r = self.heights[(c + 1).min(cols - 1)];
                let curv = (h_l + h_r) * 0.5 - self.heights[c];
                let ao = (1.0 - (curv * 0.04).clamp(0.0, 0.28))
                    * (1.0 + (-curv * 0.015).clamp(0.0, 0.06));
                color[0] *= ao;
                color[1] *= ao;
                color[2] *= ao;
                verts.push(LitVertex {
                    pos: positions[idx],
                    normal: n,
                    color,
                });
            }
        }
        self.bank_pos = positions;
        self.bank_colors = colors;
        verts
    }

    /// Frost crystals creeping from the four window corners:
    /// fine branching ribbons (tapered, alpha-faded) whose reach
    /// breathes slowly in/out over ~2 minutes. Non-indexed tris.
    fn build_frost_vertices(&mut self, lw: f32, lh: f32) -> Vec<LitVertex> {
        fn hash1(n: f32) -> f32 {
            (n.sin() * 43758.55).fract()
        }
        let z = -9.85f32;
        let scale = (-z) / UI_DEPTH;
        let w2 = |px: f32| (px - lw / 2.0) / 100.0 * scale;
        let w2y = |py: f32| (lh / 2.0 - py) / 100.0 * scale;
        let breathe = 0.62 + 0.38 * (0.5 + 0.5 * (self.time * 0.05).sin());
        let max_r = (lw.min(lh) * 0.26).clamp(90.0, 185.0) * breathe;
        let normal = [0.0, 0.0, 1.0];
        let mut verts: Vec<LitVertex> = std::mem::take(&mut self.scratch_frost);
        verts.clear();

        // One tapered, alpha-faded ribbon from `base` along `dir`.
        let ribbon = |verts: &mut Vec<LitVertex>,
                      base: [f32; 2],
                      dir: [f32; 2],
                      len: f32,
                      width0: f32,
                      alpha0: f32| {
            let perp = [-dir[1], dir[0]];
            let segs = 3usize;
            let mut prev: Option<([f32; 2], [f32; 2])> = None;
            for i in 0..=segs {
                let t = i as f32 / segs as f32;
                let c = [base[0] + dir[0] * len * t, base[1] + dir[1] * len * t];
                let hw = width0 * (1.0 - 0.85 * t) * 0.5;
                let left = [c[0] + perp[0] * hw, c[1] + perp[1] * hw];
                let right = [c[0] - perp[0] * hw, c[1] - perp[1] * hw];
                if let Some((pl, pr)) = prev {
                    let mk = |pt: [f32; 2], a: f32| LitVertex {
                        pos: [w2(pt[0]), w2y(pt[1]), z],
                        normal,
                        // Bright but below the shader's emissive
                        // threshold, so lambert keeps it luminous.
                        color: [1.45, 1.52, 1.62, a],
                    };
                    let a_prev = alpha0 * (1.0 - (i as f32 - 1.0) / segs as f32);
                    let a_cur = alpha0 * (1.0 - t);
                    verts.extend([
                        mk(pl, a_prev),
                        mk(pr, a_prev),
                        mk(left, a_cur),
                        mk(pr, a_prev),
                        mk(right, a_cur),
                        mk(left, a_cur),
                    ]);
                }
                prev = Some((left, right));
            }
        };

        // (corner px, start angle degrees) in y-down screen space.
        let band_bottom = lh - STATUS_H_PX;
        let corners: [(f32, f32, f32); 4] = [
            (0.0, BAND_TOP_PX, 0.0),
            (lw, BAND_TOP_PX, 90.0),
            (lw, band_bottom, 180.0),
            (0.0, band_bottom, 270.0),
        ];
        let rays = 9usize;
        for (ci, (cx, cy, start_deg)) in corners.iter().enumerate() {
            for i in 0..rays {
                let a = (start_deg + (i as f32 + 0.5) / rays as f32 * 90.0).to_radians();
                let (sin_a, cos_a) = a.sin_cos();
                let dir = [cos_a, sin_a];
                let len = max_r * (0.72 + 0.28 * hash1(ci as f32 * 31.0 + i as f32 * 7.0));
                let base = [*cx, *cy];
                ribbon(&mut verts, base, dir, len, 4.6, 0.62);
                // Side branches at 40% and 65% along the ray.
                for (idx, (_bt, blen_t)) in
                    [(0usize, 0.30f32), (1usize, 0.20f32)].iter().enumerate()
                {
                    let bt = if idx == 0 { 0.40 } else { 0.65 };
                    let bp = [base[0] + dir[0] * len * bt, base[1] + dir[1] * len * bt];
                    for sgn in [1.0f32, -1.0] {
                        let ba = a + sgn * 0.62;
                        let (bs, bc) = ba.sin_cos();
                        ribbon(&mut verts, bp, [bc, bs], len * blen_t, 2.4, 0.42);
                    }
                }
            }
        }
        verts
    }

    /// Gust streak ribbons (non-indexed tris) in logical px space.
    fn build_streak_vertices(&self, lw: f32, lh: f32) -> Vec<LitVertex> {
        let mut verts: Vec<LitVertex> = Vec::new();
        let normal = [0.0, 0.0, 1.0];
        for st in &self.streaks {
            let alpha = 0.32 * (st.life / st.max_life).clamp(0.0, 1.0);
            let color = [0.90, 0.95, 1.0, alpha];
            let scale = (-st.z) / UI_DEPTH;
            let w = |px: f32| (px - lw / 2.0) / 100.0 * scale;
            let wy = |py: f32| (lh / 2.0 - py) / 100.0 * scale;
            let thick = 0.9;
            let head_top = LitVertex {
                pos: [w(st.x), wy(st.y - thick), st.z],
                normal,
                color,
            };
            let head_bot = LitVertex {
                pos: [w(st.x), wy(st.y + thick), st.z],
                normal,
                color,
            };
            let tail_top = LitVertex {
                pos: [w(st.x - st.len), wy(st.y - thick + st.len * 0.05), st.z],
                normal,
                color: [0.90, 0.95, 1.0, 0.0],
            };
            let tail_bot = LitVertex {
                pos: [w(st.x - st.len), wy(st.y + thick + st.len * 0.05), st.z],
                normal,
                color: [0.90, 0.95, 1.0, 0.0],
            };
            verts.extend([head_top, head_bot, tail_top, head_bot, tail_bot, tail_top]);
        }
        verts
    }

    fn make_uniforms(&self, lw: f32, lh: f32) -> Uniforms {
        let aspect = lw / lh;
        let fov_y = 2.0 * ((lh / 200.0) / UI_DEPTH).atan();
        let f = 1.0 / (fov_y / 2.0).tan();
        let (near, far) = (0.5f32, 30.0f32);
        // Perspective (column-major), wgpu clip z in 0..=1.
        let p: [[f32; 4]; 4] = [
            [f / aspect, 0.0, 0.0, 0.0],
            [0.0, f, 0.0, 0.0],
            [0.0, 0.0, far / (near - far), -1.0],
            [0.0, 0.0, (near * far) / (near - far), 0.0],
        ];
        // View: identity (fixed camera looking down -Z, up +Y).
        let v: [[f32; 4]; 4] = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        Uniforms {
            view_proj: mat_mul(p, v),
            cam_right: [1.0, 0.0, 0.0],
            _p0: 0.0,
            cam_up: [0.0, 1.0, 0.0],
            time: self.time,
        }
    }

    /// Draws bank + icicles + flakes into the (depth-carrying) pass.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_pipeline(&self.lit_pipeline);
        if self.shadow_count > 0 {
            pass.set_vertex_buffer(0, self.shadow_vertex_buffer.slice(..));
            pass.draw(0..self.shadow_count, 0..1);
        }
        pass.set_vertex_buffer(0, self.bank_vertex_buffer.slice(..));
        pass.set_index_buffer(self.bank_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let bank_indices = ((self.cols.saturating_sub(1)) * (BANK_ROWS.len() - 1) * 6) as u32;
        if bank_indices > 0 {
            pass.draw_indexed(0..bank_indices, 0, 0..1);
        }
        if self.icicle_index_count > 0 {
            pass.set_vertex_buffer(0, self.icicle_vertex_buffer.slice(..));
            pass.set_index_buffer(
                self.icicle_index_buffer.slice(..),
                wgpu::IndexFormat::Uint32,
            );
            pass.draw_indexed(0..self.icicle_index_count, 0, 0..1);
        }
        if self.garland_index_count > 0 {
            pass.set_vertex_buffer(0, self.garland_vertex_buffer.slice(..));
            pass.set_index_buffer(
                self.garland_index_buffer.slice(..),
                wgpu::IndexFormat::Uint32,
            );
            pass.draw_indexed(0..self.garland_index_count, 0, 0..1);
        }
        if self.frost_count > 0 {
            pass.set_vertex_buffer(0, self.frost_vertex_buffer.slice(..));
            pass.draw(0..self.frost_count, 0..1);
        }
        if self.streak_count > 0 {
            pass.set_vertex_buffer(0, self.streak_vertex_buffer.slice(..));
            pass.draw(0..self.streak_count, 0..1);
        }
        if self.crystal_count > 0 {
            pass.set_vertex_buffer(0, self.crystal_vertex_buffer.slice(..));
            pass.draw(0..self.crystal_count, 0..1);
        }
        if self.flake_count > 0 {
            pass.set_pipeline(&self.flake_pipeline);
            pass.set_vertex_buffer(0, self.flake_buffer.slice(..));
            pass.draw(0..6, 0..self.flake_count);
        }
    }
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / len, v[1] / len, v[2] / len]
}
fn mat_mul(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    // Column-major multiply a * b.
    let mut out = [[0.0; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[k][row] * b[col][k];
            }
            out[col][row] = sum;
        }
    }
    out
}

fn build_bank_indices(cols: usize, rows: usize) -> Vec<u32> {
    let mut indices = Vec::with_capacity((cols - 1) * (rows - 1) * 6);
    for r in 0..rows - 1 {
        for c in 0..cols - 1 {
            let a = (r * cols + c) as u32;
            let b = a + 1;
            let d = a + cols as u32;
            let e = d + 1;
            indices.extend([a, d, b, b, d, e]);
        }
    }
    indices
}

/// Prominent varied icicles hanging from the underside of the
/// topbar (logical py == TOOLBAR_H = 40), in clusters: mostly
/// 18-52px with one long 56-95px spike per cluster. Returns the
/// mesh plus drip spawn points (logical px tips).
fn build_icicles(lw: f32, lh: f32) -> IcicleMesh {
    let mut verts: Vec<LitVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut tips: Vec<(f32, f32)> = Vec::new();
    let mut rng = Rng(0x51ab_3f19_77d2_1c04);
    let z = -9.7f32;
    let scale = (-z) / UI_DEPTH;
    let top_y = (lh / 2.0 - 40.0) / 100.0 * scale;
    let color = [0.82, 0.90, 0.99, 0.92];
    let apex_color = [1.0, 1.1, 1.2, 0.95];
    let segments = 8usize;
    let mut cluster_x = 26.0 + rng.range(0.0, 50.0);
    while cluster_x < lw - 26.0 && verts.len() + 9 <= MAX_ICICLE_VERTS {
        // Keep clusters clear of the toolbar buttons at both ends.
        if cluster_x > 175.0 && cluster_x < lw - 70.0 {
            let count = (rng.range(2.0, 6.0)) as usize;
            let mut long_used = false;
            for _ in 0..count {
                if verts.len() + 9 > MAX_ICICLE_VERTS {
                    break;
                }
                let ix = cluster_x + rng.range(-22.0, 22.0);
                if ix < 8.0 || ix > lw - 8.0 {
                    continue;
                }
                let len_px = if !long_used && rng.next() < 0.5 {
                    long_used = true;
                    rng.range(56.0, 95.0)
                } else {
                    rng.range(18.0, 52.0)
                };
                let rad_px = (2.4 + len_px * 0.032 + rng.range(0.0, 0.9)).min(6.8);
                let cx = (ix - lw / 2.0) / 100.0 * scale;
                let r_world = rad_px / 100.0 * scale;
                let len_world = len_px / 100.0 * scale;
                let apex_idx = verts.len() as u32;
                verts.push(LitVertex {
                    pos: [cx, top_y - len_world, z],
                    normal: normalize3([0.0, -1.0, 0.15]),
                    color: apex_color,
                });
                let ring_start = verts.len() as u32;
                for i in 0..=segments {
                    let a = i as f32 / segments as f32 * std::f32::consts::TAU;
                    let (sin_a, cos_a) = a.sin_cos();
                    verts.push(LitVertex {
                        pos: [cx + cos_a * r_world, top_y, z + sin_a * r_world * 0.55],
                        normal: normalize3([cos_a, (rad_px / len_px) * 0.8, sin_a * 0.55]),
                        color,
                    });
                }
                for i in 0..segments as u32 {
                    indices.extend([apex_idx, ring_start + i + 1, ring_start + i]);
                }
                tips.push((ix, 40.0 + len_px));
            }
        }
        cluster_x += rng.range(105.0, 225.0);
    }
    (verts, indices, tips)
}

/// Garland swagged under the topbar: dark wire ribbons on catenary
/// curves plus glowing emissive bulb spheres (HDR vertex colours,
/// see the lit shader). Also returns bulb world positions + phases
/// for additive halo sprites.
fn build_garland(lw: f32, lh: f32) -> GarlandMesh {
    let mut verts: Vec<LitVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut bulbs: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut rng = Rng(0x27d4_eb2f_1656_9a01);
    let z = -9.35f32;
    let scale = (-z) / UI_DEPTH;
    let wx = |px: f32| (px - lw / 2.0) / 100.0 * scale;
    let wy = |py: f32| (lh / 2.0 - py) / 100.0 * scale;
    let palette: [[f32; 4]; 4] = [
        [2.9, 1.9, 0.65, 1.0],
        [2.9, 0.9, 0.55, 1.0],
        [0.75, 2.2, 2.5, 1.0],
        [2.4, 1.1, 2.2, 1.0],
    ];
    let wire_color = [0.10, 0.10, 0.12, 1.0];

    // Anchor points along the topbar underside.
    let mut anchors: Vec<f32> = vec![18.0];
    while *anchors.last().unwrap() < lw - 60.0 {
        let next = anchors.last().unwrap() + rng.range(230.0, 320.0);
        anchors.push(next);
    }
    if let Some(last) = anchors.last_mut() {
        *last = lw - 18.0;
    }

    let sphere_rad = 3.4f32 / 100.0 * scale;
    let mut bulb_idx = 0usize;
    for pair in anchors.windows(2) {
        let (x0, x1) = (pair[0], pair[1]);
        if x1 - x0 < 40.0 {
            continue;
        }
        let sag = rng.range(24.0, 40.0);
        let curve_py = |px: f32| -> f32 {
            let t = ((px - x0) / (x1 - x0)).clamp(0.0, 1.0);
            44.0 + sag * (1.0 - (2.0 * t - 1.0).powi(2))
        };
        // Wire ribbon along the swag.
        let segs = 22usize;
        let mut prev: Option<(u32, u32)> = None;
        for i in 0..=segs {
            if verts.len() + 2 > MAX_GARLAND_VERTS {
                break;
            }
            let px = x0 + (x1 - x0) * i as f32 / segs as f32;
            let py = curve_py(px);
            let base = verts.len() as u32;
            for dy in [-0.9f32, 0.9] {
                verts.push(LitVertex {
                    pos: [wx(px), wy(py + dy), z],
                    normal: [0.0, 0.0, 1.0],
                    color: wire_color,
                });
            }
            if let Some((pa, pb)) = prev {
                indices.extend([pa, pb, base, pb, base + 1, base]);
            }
            prev = Some((base, base + 1));
        }
        // Bulbs hanging just below the wire.
        let mut bx = x0 + 16.0;
        while bx < x1 - 8.0 {
            if verts.len() + 54 > MAX_GARLAND_VERTS || indices.len() + 240 > MAX_GARLAND_INDICES {
                break;
            }
            let py = curve_py(bx) + 6.0 + 3.4;
            let cx = wx(bx);
            let cy = wy(py);
            let color = palette[bulb_idx % palette.len()];
            bulb_idx += 1;
            let phase = rng.range(0.0, std::f32::consts::TAU);
            bulbs.push((cx, cy, z, phase));
            let base = verts.len() as u32;
            let lats = 5usize;
            let lons = 8usize;
            for la in 0..=lats {
                let phi =
                    -std::f32::consts::FRAC_PI_2 + la as f32 / lats as f32 * std::f32::consts::PI;
                let (sin_p, cos_p) = phi.sin_cos();
                for lo in 0..=lons {
                    let th = lo as f32 / lons as f32 * std::f32::consts::TAU;
                    let (sin_t, cos_t) = th.sin_cos();
                    let n = [cos_p * cos_t, sin_p, cos_p * sin_t];
                    verts.push(LitVertex {
                        pos: [
                            cx + n[0] * sphere_rad,
                            cy + n[1] * sphere_rad,
                            z + n[2] * sphere_rad,
                        ],
                        normal: n,
                        color,
                    });
                }
            }
            for la in 0..lats {
                for lo in 0..lons {
                    let a = base + (la * (lons + 1) + lo) as u32;
                    let b = a + 1;
                    let d = a + (lons + 1) as u32;
                    let e = d + 1;
                    indices.extend([a, d, b, b, d, e]);
                }
            }
            bx += rng.range(30.0, 42.0);
        }
    }
    (verts, indices, bulbs)
}

// ---------------------------------------------------------------------
// Bloom chain for the snow pass: the 3D snow scene renders into an
// offscreen texture, a bright-pass + separable blur pyramid extracts
// glow, and the result is composited (additively) over the UI.

const BLOOM_SHADER: &str = r#"
struct BloomU {
    dir: vec2<f32>,
    threshold: f32,
    intensity: f32,
    mode: f32,
    _p: f32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: BloomU;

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
    let c = textureSample(tex, samp, in.uv);
    if (u.mode < 0.5) {
        // Bright pass: soft-knee extraction above threshold.
        let l = max(max(c.r, c.g), c.b);
        let knee = smoothstep(u.threshold, u.threshold + 0.35, l);
        return vec4<f32>(c.rgb * knee, 1.0);
    }
    if (u.mode < 1.5) {
        // Separable gaussian blur (9 taps along u.dir).
        var sum = c.rgb * 0.227027;
        sum += textureSample(tex, samp, in.uv + u.dir * 1.3846).rgb * 0.3162162;
        sum += textureSample(tex, samp, in.uv - u.dir * 1.3846).rgb * 0.3162162;
        sum += textureSample(tex, samp, in.uv + u.dir * 3.2308).rgb * 0.0702703;
        sum += textureSample(tex, samp, in.uv - u.dir * 3.2308).rgb * 0.0702703;
        return vec4<f32>(sum, 1.0);
    }
    if (u.mode < 2.5) {
        // Copy (normal alpha composite of the snow scene).
        return vec4<f32>(c.rgb * u.intensity, c.a);
    }
    // Additive bloom tap.
    return vec4<f32>(c.rgb * u.intensity, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BloomUniforms {
    dir: [f32; 2],
    threshold: f32,
    intensity: f32,
    mode: f32,
    _p: f32,
}

const BLOOM_SLOTS: u64 = 16;
const BLOOM_SLOT_STRIDE: u64 = 256;

pub struct BloomChain {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    replace_pipeline: wgpu::RenderPipeline,
    alpha_pipeline: wgpu::RenderPipeline,
    add_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    snow_tex: Option<wgpu::Texture>,
    quarter_a: Option<wgpu::Texture>,
    quarter_b: Option<wgpu::Texture>,
    eighth_a: Option<wgpu::Texture>,
    eighth_b: Option<wgpu::Texture>,
    dims: (u32, u32),
}

fn bloom_texture(
    device: &wgpu::Device,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

impl BloomChain {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Snow Bloom Layout"),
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
                            std::mem::size_of::<BloomUniforms>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Snow Bloom Shader"),
            source: wgpu::ShaderSource::Wgsl(BLOOM_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Snow Bloom Pipeline Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make_pipeline =
            |label: &str, blend: Option<wgpu::BlendState>| -> wgpu::RenderPipeline {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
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
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let replace_pipeline = make_pipeline("Snow Bloom Replace", None);
        let alpha_pipeline =
            make_pipeline("Snow Bloom Alpha", Some(wgpu::BlendState::ALPHA_BLENDING));
        let add_pipeline = make_pipeline("Snow Bloom Additive", Some(wgpu::BlendState::ADDITIVE));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Snow Bloom Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let uniform_buffer = empty_buffer(
            device,
            "Snow Bloom Uniforms",
            BLOOM_SLOTS * BLOOM_SLOT_STRIDE,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        Self {
            format,
            layout,
            sampler,
            replace_pipeline,
            alpha_pipeline,
            add_pipeline,
            uniform_buffer,
            snow_tex: None,
            quarter_a: None,
            quarter_b: None,
            eighth_a: None,
            eighth_b: None,
            dims: (0, 0),
        }
    }

    /// (Re)creates the chain textures for the given physical size.
    pub fn ensure(&mut self, device: &wgpu::Device, w: u32, h: u32) -> bool {
        if self.dims == (w, h) && self.snow_tex.is_some() {
            return true;
        }
        if w == 0 || h == 0 {
            return false;
        }
        // Snow scene texture matches the surface format so the
        // existing snow pipelines can render into it.
        let format = self.format;
        self.snow_tex = Some(bloom_texture(device, "Snow Scene", w, h, format));
        let (qw, qh) = ((w / 4).max(1), (h / 4).max(1));
        let (ew, eh) = ((w / 8).max(1), (h / 8).max(1));
        self.quarter_a = Some(bloom_texture(device, "Snow Bloom QA", qw, qh, format));
        self.quarter_b = Some(bloom_texture(device, "Snow Bloom QB", qw, qh, format));
        self.eighth_a = Some(bloom_texture(device, "Snow Bloom EA", ew, eh, format));
        self.eighth_b = Some(bloom_texture(device, "Snow Bloom EB", ew, eh, format));
        self.dims = (w, h);
        true
    }

    pub fn snow_view(&self) -> Option<wgpu::TextureView> {
        self.snow_tex
            .as_ref()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        src: &wgpu::Texture,
        pipeline: &wgpu::RenderPipeline,
        mode: f32,
        threshold: f32,
        intensity: f32,
        dir: [f32; 2],
        slot: u64,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        queue.write_buffer(
            &self.uniform_buffer,
            slot * BLOOM_SLOT_STRIDE,
            bytemuck::bytes_of(&BloomUniforms {
                dir,
                threshold,
                intensity,
                mode,
                _p: 0.0,
            }),
        );
        let bind_group =
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Snow Bloom Bind Group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(
                            &src.create_view(&wgpu::TextureViewDescriptor::default()),
                        ),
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
                                std::mem::size_of::<BloomUniforms>() as u64
                            ),
                        }),
                    },
                ],
            });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Snow Bloom Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[(slot * BLOOM_SLOT_STRIDE) as u32]);
        pass.draw(0..3, 0..1);
    }

    /// Bright-extracts + blurs the snow scene texture and composites
    /// scene + bloom additively onto the surface view.
    pub fn composite(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        surface_view: &wgpu::TextureView,
    ) {
        let (Some(snow), Some(qa), Some(qb), Some(ea), Some(eb)) = (
            &self.snow_tex,
            &self.quarter_a,
            &self.quarter_b,
            &self.eighth_a,
            &self.eighth_b,
        ) else {
            return;
        };
        let (w, h) = self.dims;
        let (qw, qh) = ((w / 4).max(1) as f32, (h / 4).max(1) as f32);
        let (ew, eh) = ((w / 8).max(1) as f32, (h / 8).max(1) as f32);
        let view_of = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (qa_v, qb_v, ea_v, eb_v) = (view_of(qa), view_of(qb), view_of(ea), view_of(eb));
        let clear = wgpu::LoadOp::Clear(wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        });
        let mut slot = 0u64;
        let mut next_slot = || {
            let s = slot;
            slot += 1;
            s
        };
        // Bright pass: snow -> QA (quarter res).
        self.pass(
            device,
            queue,
            encoder,
            &qa_v,
            snow,
            &self.replace_pipeline,
            0.0,
            0.72,
            1.0,
            [0.0, 0.0],
            next_slot(),
            clear,
        );
        // Blur QA <-> QB (two separable iterations).
        for _ in 0..2 {
            self.pass(
                device,
                queue,
                encoder,
                &qb_v,
                qa,
                &self.replace_pipeline,
                1.0,
                0.0,
                1.0,
                [1.0 / qw, 0.0],
                next_slot(),
                clear,
            );
            self.pass(
                device,
                queue,
                encoder,
                &qa_v,
                qb,
                &self.replace_pipeline,
                1.0,
                0.0,
                1.0,
                [0.0, 1.0 / qh],
                next_slot(),
                clear,
            );
        }
        // Downsample QA -> EA, blur EA <-> EB.
        self.pass(
            device,
            queue,
            encoder,
            &ea_v,
            qa,
            &self.replace_pipeline,
            1.0,
            0.0,
            1.0,
            [1.0 / ew, 0.0],
            next_slot(),
            clear,
        );
        self.pass(
            device,
            queue,
            encoder,
            &eb_v,
            ea,
            &self.replace_pipeline,
            1.0,
            0.0,
            1.0,
            [0.0, 1.0 / eh],
            next_slot(),
            clear,
        );
        self.pass(
            device,
            queue,
            encoder,
            &ea_v,
            eb,
            &self.replace_pipeline,
            1.0,
            0.0,
            1.0,
            [1.0 / ew, 0.0],
            next_slot(),
            clear,
        );
        self.pass(
            device,
            queue,
            encoder,
            &eb_v,
            ea,
            &self.replace_pipeline,
            1.0,
            0.0,
            1.0,
            [0.0, 1.0 / eh],
            next_slot(),
            clear,
        );
        // Composite: snow scene (alpha), then bloom taps (additive).
        self.pass(
            device,
            queue,
            encoder,
            surface_view,
            snow,
            &self.alpha_pipeline,
            2.0,
            0.0,
            1.0,
            [0.0, 0.0],
            next_slot(),
            wgpu::LoadOp::Load,
        );
        self.pass(
            device,
            queue,
            encoder,
            surface_view,
            qa,
            &self.add_pipeline,
            3.0,
            0.0,
            0.6,
            [0.0, 0.0],
            next_slot(),
            wgpu::LoadOp::Load,
        );
        self.pass(
            device,
            queue,
            encoder,
            surface_view,
            ea,
            &self.add_pipeline,
            3.0,
            0.0,
            0.4,
            [0.0, 0.0],
            next_slot(),
            wgpu::LoadOp::Load,
        );
    }
}

/// One tumbling octahedron crystal (8 flat-shaded triangles).
fn push_octahedron(
    out: &mut Vec<LitVertex>,
    pos: [f32; 3],
    size: f32,
    ax: f32,
    ay: f32,
    alpha: f32,
) {
    let rot = |v: [f32; 3]| -> [f32; 3] {
        // Rx(ax) then Ry(ay).
        let (sx, cx) = ax.sin_cos();
        let v = [v[0], v[1] * cx - v[2] * sx, v[1] * sx + v[2] * cx];
        let (sy, cy) = ay.sin_cos();
        [v[0] * cy + v[2] * sy, v[1], -v[0] * sy + v[2] * cy]
    };
    let s = size * 0.5;
    let base = [
        [s, 0.0, 0.0],
        [-s, 0.0, 0.0],
        [0.0, s, 0.0],
        [0.0, -s, 0.0],
        [0.0, 0.0, s],
        [0.0, 0.0, -s],
    ];
    // Fixed array (no per-flake allocation in the frame loop).
    let verts: [[f32; 3]; 6] = std::array::from_fn(|i| {
        let r = rot(base[i]);
        [pos[0] + r[0], pos[1] + r[1], pos[2] + r[2]]
    });
    let faces: [(usize, usize, usize); 8] = [
        (2, 0, 4),
        (2, 4, 1),
        (2, 1, 5),
        (2, 5, 0),
        (3, 4, 0),
        (3, 1, 4),
        (3, 5, 1),
        (3, 0, 5),
    ];
    let color = [0.94, 0.97, 1.03, alpha];
    for (a, b, c) in faces {
        let (pa, pb, pc) = (verts[a], verts[b], verts[c]);
        let n = normalize3(cross3(sub3(pb, pa), sub3(pc, pa)));
        for p in [pa, pb, pc] {
            out.push(LitVertex {
                pos: p,
                normal: n,
                color,
            });
        }
    }
}

/// Soft contact-shadow strip where the snowbank meets the status
/// bar (dark gradient fading upward), rebuilt on resize.
fn build_shadow(lw: f32, lh: f32) -> Vec<LitVertex> {
    let z = -9.95f32;
    let scale = (-z) / UI_DEPTH;
    let base_py = lh - STATUS_H_PX;
    let mut verts: Vec<LitVertex> = Vec::new();
    let mk = |px: f32, py: f32, alpha: f32| LitVertex {
        pos: [
            (px - lw / 2.0) / 100.0 * scale,
            (lh / 2.0 - py) / 100.0 * scale,
            z,
        ],
        normal: [0.0, 0.0, 1.0],
        color: [0.02, 0.02, 0.03, alpha],
    };
    let mut x = -40.0;
    while x < lw + 40.0 && verts.len() + 6 <= MAX_SHADOW_VERTS {
        let (x0, x1) = (x, x + 24.0);
        verts.extend([
            mk(x0, base_py, 0.38),
            mk(x0, base_py - 36.0, 0.0),
            mk(x1, base_py, 0.38),
            mk(x1, base_py, 0.38),
            mk(x0, base_py - 36.0, 0.0),
            mk(x1, base_py - 36.0, 0.0),
        ]);
        x += 24.0;
    }
    verts
}
