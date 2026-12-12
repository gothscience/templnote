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
    preset: f32,
    use_image: f32,
    _p0: f32,
    _p1: f32,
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
fn preset_color(p: f32, t: f32) -> vec3<f32> {
    var a: vec3<f32>;
    var b: vec3<f32>;
    var c: vec3<f32>;
    if (p < 0.5) {
        // Dusk: deep violet -> rose -> amber
        a = vec3<f32>(0.05, 0.03, 0.12);
        b = vec3<f32>(0.45, 0.12, 0.30);
        c = vec3<f32>(0.85, 0.42, 0.20);
    } else if (p < 1.5) {
        // Aurora: deep teal -> green -> violet
        a = vec3<f32>(0.01, 0.10, 0.14);
        b = vec3<f32>(0.05, 0.45, 0.35);
        c = vec3<f32>(0.35, 0.20, 0.55);
    } else if (p < 2.5) {
        // Ocean: navy -> teal -> aqua
        a = vec3<f32>(0.01, 0.06, 0.16);
        b = vec3<f32>(0.03, 0.30, 0.42);
        c = vec3<f32>(0.25, 0.62, 0.66);
    } else if (p < 3.5) {
        // Ember: dark brown -> burnt orange -> gold
        a = vec3<f32>(0.08, 0.04, 0.02);
        b = vec3<f32>(0.45, 0.18, 0.05);
        c = vec3<f32>(0.85, 0.50, 0.15);
    } else {
        // Loading placeholder: neutral dark (never a gradient).
        a = vec3<f32>(0.02, 0.02, 0.03);
        b = vec3<f32>(0.02, 0.02, 0.03);
        c = vec3<f32>(0.02, 0.02, 0.03);
    }
    var col = mix(a, b, smoothstep(0.0, 0.55, t));
    col = mix(col, c, smoothstep(0.5, 1.0, t));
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
    let t = clamp(in.uv.y * 0.75 + in.uv.x * 0.25, 0.0, 1.0);
    var col = preset_color(u.preset, t);
    // Soft diagonal banding so gradients feel photographic.
    col *= 1.0 + 0.05 * sin(in.uv.x * 12.56 + in.uv.y * 4.0 + t * 9.0);
    if (u.preset > 0.5 && u.preset < 1.5) {
        // Aurora curtains.
        let band = pow(max(sin(in.uv.x * 18.0 + t * 10.0), 0.0), 3.0);
        col += vec3<f32>(0.0, 0.25, 0.12) * band * 0.6;
    }
    return vec4<f32>(col, 1.0);
}
"#;

const BLUR_SHADER: &str = r#"
struct BlurU {
    dir: vec2<f32>,
    _p0: f32,
    _p1: f32,
    _p2: f32,
    _p3: f32,
    _p4: f32,
    _p5: f32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: BlurU;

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
    var sum = textureSample(tex, samp, in.uv).rgb * 0.227027;
    sum += textureSample(tex, samp, in.uv + u.dir * 1.3846).rgb * 0.3162162;
    sum += textureSample(tex, samp, in.uv - u.dir * 1.3846).rgb * 0.3162162;
    sum += textureSample(tex, samp, in.uv + u.dir * 3.2308).rgb * 0.0702703;
    sum += textureSample(tex, samp, in.uv - u.dir * 3.2308).rgb * 0.0702703;
    return vec4<f32>(sum, 1.0);
}
"#;

const FROST_SHADER: &str = r#"
struct Globals {
    screen_size: vec2<f32>,
    transition: f32,
    _pad: f32,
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
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bg = textureSample(tex, samp, in.uv).rgb;
    // Frosted glass: the blurred backdrop as-is (no dark tint),
    // crossfading from the previous background during transitions.
    // The quad alpha is the output alpha (blended by the pipeline):
    // static chrome quads push 1.0, popup windows push their current
    // fade alpha so closing animations melt into the scene instead
    // of leaving an opaque rectangle that snaps away at removal.
    let prev = textureSample(prev_tex, samp, in.uv).rgb;
    return vec4<f32>(mix(prev, bg, globals.transition), in.color.a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BgUniforms {
    src_size: [f32; 2],
    dst_size: [f32; 2],
    preset: f32,
    use_image: f32,
    _p0: f32,
    _p1: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurUniforms {
    dir: [f32; 2],
    _p: [f32; 6],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrostGlobals {
    screen_size: [f32; 2],
    transition: f32,
    _pad: f32,
}

const TRANSITION_DUR: std::time::Duration = std::time::Duration::from_millis(450);

const SLOTS: u64 = 16;
const SLOT_STRIDE: u64 = 256;

type DecodedWallpaper = Option<(Vec<u8>, u32, u32)>;

pub struct Backdrop {
    format: wgpu::TextureFormat,
    enabled: bool,
    preset: u32,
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
    blur_a: Option<wgpu::Texture>,
    blur_b: Option<wgpu::Texture>,
    dims: (u32, u32),
    dirty: bool,
    bg_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    frost_pipeline: wgpu::RenderPipeline,
    source_layout: wgpu::BindGroupLayout,
    frost_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    frost_globals: wgpu::Buffer,
    frost_bind_group: Option<wgpu::BindGroup>,
    /// Quarter-res blurred copy of the rendered scene, for popup
    /// windows that frost over actual document content.
    scene_blur_a: Option<wgpu::Texture>,
    scene_blur_b: Option<wgpu::Texture>,
    scene_blur_dims: (u32, u32),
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
                        min_binding_size: std::num::NonZeroU64::new(32),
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
                        min_binding_size: std::num::NonZeroU64::new(16),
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
        let blur_pipeline = make_source_pipeline("Backdrop Blur", BLUR_SHADER);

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
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let scene_frost_globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Scene Frost Globals"),
            contents: bytemuck::bytes_of(&FrostGlobals {
                screen_size: [1.0, 1.0],
                transition: 1.0,
                _pad: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            format,
            enabled: false,
            preset: 0,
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
            blur_a: None,
            blur_b: None,
            dims: (0, 0),
            dirty: true,
            bg_pipeline,
            blur_pipeline,
            frost_pipeline,
            source_layout,
            frost_layout,
            sampler,
            uniform_buffer,
            frost_globals,
            frost_bind_group: None,
            scene_blur_a: None,
            scene_blur_b: None,
            scene_blur_dims: (0, 0),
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

    pub fn frost_bind_group(&self) -> Option<&wgpu::BindGroup> {
        self.frost_bind_group.as_ref()
    }

    /// Blurs a rendered source texture (the cached scene) at a
    /// resolution/tap spacing driven by the Settings blur level
    /// (0 = sharp full-res copy, 1 = quarter-res heavy frost) and
    /// returns a frost bind group sampling it, so popup windows
    /// show the actual content behind them blurred. Uses uniform
    /// slots 7..=12 (the wallpaper blur chain uses 1..=6).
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
        // The Settings blur slider drives both the working
        // resolution (full-res at 0, quarter-res at 1) and the tap
        // spacing, so 0 is a sharp copy and 1 is the heavy frost.
        let frac = 1.0 - 0.75 * level;
        let qw = ((phys_w as f32 * frac) as u32).max(1);
        let qh = ((phys_h as f32 * frac) as u32).max(1);
        if self.scene_blur_dims != (qw, qh)
            || self.scene_blur_a.is_none()
            || self.scene_blur_b.is_none()
        {
            let usage =
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            self.scene_blur_a = Some(texture(device, "Scene BlurA", qw, qh, self.format, usage));
            self.scene_blur_b = Some(texture(device, "Scene BlurB", qw, qh, self.format, usage));
            self.scene_blur_dims = (qw, qh);
        }
        queue.write_buffer(
            &self.scene_frost_globals,
            0,
            bytemuck::bytes_of(&FrostGlobals {
                screen_size: [phys_w as f32, phys_h as f32],
                transition: 1.0,
                _pad: 0.0,
            }),
        );
        let (a, b) = (self.scene_blur_a.clone()?, self.scene_blur_b.clone()?);
        let view_of = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let bs = level * 9.0 * frac;
        let hops: [(&wgpu::Texture, &wgpu::Texture, [f32; 2]); 6] = [
            (&b, source, [bs / qw as f32, 0.0]),
            (&a, &b, [0.0, bs / qh as f32]),
            (&b, &a, [bs / qw as f32, 0.0]),
            (&a, &b, [0.0, bs / qh as f32]),
            (&b, &a, [bs / qw as f32, 0.0]),
            (&a, &b, [0.0, bs / qh as f32]),
        ];
        for (i, (target, src, dir)) in hops.iter().enumerate() {
            let slot = 7 + i as u64;
            queue.write_buffer(
                &self.uniform_buffer,
                slot * SLOT_STRIDE,
                bytemuck::bytes_of(&BlurUniforms {
                    dir: *dir,
                    _p: [0.0; 6],
                }),
            );
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Scene Blur Bind Group"),
                layout: &self.source_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view_of(src)),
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
                            size: std::num::NonZeroU64::new(32),
                        }),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Blur Pass"),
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
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, &bind_group, &[(slot * SLOT_STRIDE) as u32]);
            pass.draw(0..3, 0..1);
        }
        Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scene Frost Bind Group"),
            layout: &self.frost_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_of(&a)),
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
                    resource: wgpu::BindingResource::TextureView(&view_of(&a)),
                },
            ],
        }))
    }

    /// Parses `none` / `gradient:N` / `wallpaper:/path`.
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
        if let Some(rest) = spec.strip_prefix("gradient:") {
            self.preset = rest.parse::<u32>().unwrap_or(0).min(3);
            // Keep any decoded wallpaper cached for instant re-use;
            // the gradient simply becomes the active source.
            self.active_image = false;
            self.enabled = true;
            self.source_dirty = true;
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
                self.preset = 0;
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
                self.preset = 4;
                self.source_dirty = true;
                self.dirty = true;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_rx = None;
                self.pending_path = None;
                self.active_image = false;
                self.preset = 4;
                self.dirty = true;
                true
            }
        }
    }

    fn ensure_textures(&mut self, device: &wgpu::Device, w: u32, h: u32, queue: &wgpu::Queue) {
        if self.dims == (w, h) && self.src_q.is_some() {
            return;
        }
        let (qw, qh) = ((w / 4).max(1), (h / 4).max(1));
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        self.prev_tex = Some(texture(device, "Backdrop Prev", qw, qh, self.format, usage));
        self.transition_start = None;
        self.src_q = Some(texture(device, "Backdrop SrcQ", qw, qh, self.format, usage));
        self.blur_a = Some(texture(
            device,
            "Backdrop BlurA",
            qw,
            qh,
            self.format,
            usage,
        ));
        self.blur_b = Some(texture(
            device,
            "Backdrop BlurB",
            qw,
            qh,
            self.format,
            usage,
        ));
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
    /// changed). Cheap enough to run only on change: a quarter-res
    /// source pass + separable blur iterations.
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
        let (Some(src_q), Some(blur_a), Some(blur_b), Some(prev_tex)) = (
            self.src_q.clone(),
            self.blur_a.clone(),
            self.blur_b.clone(),
            self.prev_tex.clone(),
        ) else {
            return;
        };
        let (qw, qh) = ((phys_w / 4).max(1), (phys_h / 4).max(1));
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
                    preset: 0.0,
                    use_image: 1.0,
                    _p0: 0.0,
                    _p1: 0.0,
                }),
            );
            let copy_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Backdrop Prev Copy"),
                layout: &self.source_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view_of(&blur_a)),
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
                            size: std::num::NonZeroU64::new(32),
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
                    preset: if self.active_image && self.image_tex.is_none() {
                        // Wallpaper selected but not decoded yet:
                        // show neutral dark, never a wrong gradient.
                        4.0
                    } else {
                        self.preset as f32
                    },
                    use_image: if self.active_image && self.image_tex.is_some() {
                        1.0
                    } else {
                        0.0
                    },
                    _p0: 0.0,
                    _p1: 0.0,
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
                            size: std::num::NonZeroU64::new(32),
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

        // 2) Separable blur ping-pong src_q -> blur_b -> blur_a (x3,
        //    strong frost). Dynamic-offset slots 1..=6.
        let mut slot = 1u64;
        let mut blur_pass = |encoder: &mut wgpu::CommandEncoder,
                             target: &wgpu::Texture,
                             source: &wgpu::Texture,
                             dir: [f32; 2]| {
            queue.write_buffer(
                &self.uniform_buffer,
                slot * SLOT_STRIDE,
                bytemuck::bytes_of(&BlurUniforms { dir, _p: [0.0; 6] }),
            );
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Backdrop Blur Bind Group"),
                layout: &self.source_layout,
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
                            offset: 0,
                            size: std::num::NonZeroU64::new(32),
                        }),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Backdrop Blur Pass"),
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
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, &bind_group, &[(slot * SLOT_STRIDE) as u32]);
            pass.draw(0..3, 0..1);
            slot += 1;
        };
        // Continuous blur strength: scale the separable tap spacing.
        let bs = 0.25 + self.blur_level * 2.25;
        let dx = bs / qw as f32;
        let dy = bs / qh as f32;
        // First hop reads the source texture; then ping-pong a<->b.
        blur_pass(encoder, &blur_b, &src_q, [dx, 0.0]);
        blur_pass(encoder, &blur_a, &blur_b, [0.0, dy]);
        for _ in 0..2 {
            blur_pass(encoder, &blur_b, &blur_a, [dx, 0.0]);
            blur_pass(encoder, &blur_a, &blur_b, [0.0, dy]);
        }

        // 3) Frost bind group over the final blurred texture.
        self.frost_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Backdrop Frost Bind Group"),
            layout: &self.frost_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_of(&blur_a)),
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
