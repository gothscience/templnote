use editor_core::{BlockKind, Cursor, Document, InlineSpan, NamedColor};
use glyphon::{
    Attrs, Buffer, Cache, Color, Cursor as TextCursor, Family, FontSystem, Metrics, Resolution,
    Shaping, Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;
use wgpu::util::DeviceExt as _;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

mod highlight;
mod views;

use highlight::highlight_code_spans;
pub use views::{
    DatabaseView, PanelSide, RightPanelView, SidebarRowView, SidebarView, SlashView, StatusView,
    SwitcherView, ToolbarAction, ToolbarView,
};

const MARGIN_LEFT: f32 = 40.0;
const MARGIN_TOP: f32 = 40.0;
const LINE_HEIGHT: f32 = 30.0;
const BLOCK_GAP: f32 = 12.0;
const LEVEL_INDENT: f32 = 28.0;
const DIVIDER_HEIGHT: f32 = 28.0;
pub const SIDEBAR_ROW_H: f32 = 26.0;
pub const TOOLBAR_H: f32 = 40.0;
/// Height of the bottom status bar (excluded from the document viewport).
pub const STATUS_H: f32 = 26.0;

fn toolbar_buttons(width: f32) -> Vec<(ToolbarAction, f32, f32, &'static str)> {
    // (action, x, width, label)
    vec![
        (ToolbarAction::ToggleLeft, 8.0, 32.0, "\u{25e7}"),
        (ToolbarAction::Back, 44.0, 32.0, "\u{2039}"),
        (ToolbarAction::Forward, 80.0, 32.0, "\u{203a}"),
        (ToolbarAction::Reload, 116.0, 32.0, "\u{21bb}"),
        (ToolbarAction::ToggleRight, width - 40.0, 32.0, "\u{25e8}"),
    ]
}
const TABLE_ROW_H: f32 = 36.0;
const TABLE_HEADER_H: f32 = 36.0;

fn palette_rgb(color: NamedColor) -> (u8, u8, u8) {
    match color {
        NamedColor::Gray => (140, 148, 160),
        NamedColor::Brown => (175, 120, 85),
        NamedColor::Orange => (235, 140, 60),
        NamedColor::Yellow => (240, 200, 60),
        NamedColor::Green => (90, 200, 120),
        NamedColor::Blue => (95, 155, 250),
        NamedColor::Purple => (180, 125, 250),
        NamedColor::Pink => (245, 130, 180),
        NamedColor::Red => (240, 95, 95),
    }
}

fn span_rgb_f32(span: &InlineSpan) -> [f32; 4] {
    match span.color {
        Some(color) => {
            let (r, g, b) = palette_rgb(color);
            [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
        }
        None => [0.92, 0.93, 0.95, 1.0],
    }
}

fn metrics_for(kind: BlockKind) -> Metrics {
    match kind {
        BlockKind::Heading1 => Metrics::new(40.0, 48.0),
        BlockKind::Heading2 => Metrics::new(32.0, 40.0),
        BlockKind::Heading3 => Metrics::new(26.0, 34.0),
        BlockKind::Code => Metrics::new(20.0, 28.0),
        _ => Metrics::new(22.0, LINE_HEIGHT),
    }
}

fn placeholder_text(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Heading1 => "Heading 1",
        BlockKind::Heading2 => "Heading 2",
        BlockKind::Heading3 => "Heading 3",
        BlockKind::BulletList => "List item",
        BlockKind::NumberedList => "List item",
        BlockKind::Todo => "To-do",
        BlockKind::Quote => "Quote",
        BlockKind::Callout => "Callout",
        BlockKind::Code => "Type code...",
        _ => "Type something, press Enter for new block...",
    }
}

fn attrs_for_span(span: &InlineSpan, kind: BlockKind, default_color: Color) -> Attrs<'static> {
    let family = if span.code || kind == BlockKind::Code {
        Family::Monospace
    } else {
        Family::SansSerif
    };
    let weight = if span.bold || kind.heading_level().is_some() {
        Weight::BOLD
    } else {
        Weight::NORMAL
    };
    let style = if span.italic {
        Style::Italic
    } else {
        Style::Normal
    };
    let color = match span.color {
        Some(named) => {
            let (r, g, b) = palette_rgb(named);
            Color::rgb(r, g, b)
        }
        None if span.link.is_some() => Color::rgb(95, 155, 250),
        None => default_color,
    };
    let mut attrs = Attrs::new()
        .family(family)
        .weight(weight)
        .style(style)
        .color(color);
    if span.underline || span.link.is_some() {
        attrs = attrs.underline(glyphon::cosmic_text::UnderlineStyle::Single);
    }
    attrs
}

/// Screen rectangles (x, y, w, h) covered by a plain-text byte range
/// within a shaped buffer whose origin sits at (`left`, in the frame
/// whose blocks were laid out at `top_screen` for this block).
fn range_rects(
    buffer: &Buffer,
    seg_start: usize,
    seg_end: usize,
    top_screen: f32,
    left: f32,
) -> Vec<(f32, f32, f32, f32)> {
    let mut rects = Vec::new();
    if seg_start >= seg_end {
        return rects;
    }
    let starts = buffer_line_starts(buffer);
    for run in buffer.layout_runs() {
        let (Some(first), Some(last)) = (run.glyphs.first(), run.glyphs.last()) else {
            continue;
        };
        // Glyph indexes are line-relative; the segment range is global.
        let line_start = starts.get(run.line_i).copied().unwrap_or(0);
        let isect_start = seg_start.max(line_start + first.start);
        let isect_end = seg_end.min(line_start + last.end);
        if isect_start >= isect_end {
            continue;
        }
        let x_left = run
            .cursor_position(&TextCursor::new(run.line_i, isect_start - line_start))
            .unwrap_or(first.x);
        let mut x_right = run
            .cursor_position(&TextCursor::new(run.line_i, isect_end - line_start))
            .unwrap_or(run.line_w);
        // When the range continues past this run (wrapped line or next
        // block), highlight to the full shaped line width so trailing
        // spaces at the wrap point are covered too.
        if isect_end >= line_start + last.end && seg_end >= line_start + last.end {
            x_right = x_right.max(run.line_w);
        }
        if x_right <= x_left {
            continue;
        }
        rects.push((
            left + x_left,
            top_screen + run.line_top,
            x_right - x_left,
            run.line_height,
        ));
    }
    rects
}

/// A shaped block buffer kept between frames, keyed by block id. Reused
/// when the block's text and the wrap width haven't changed.
struct CachedBuffer {
    signature: u64,
    max_width: f32,
    buffer: Rc<Buffer>,
}

/// Cheap allocation-free cache key for a block's display spans.
fn spans_signature(kind: BlockKind, spans: &[InlineSpan], max_width: f32) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    kind.hash(&mut hasher);
    max_width.to_bits().hash(&mut hasher);
    for span in spans {
        span.hash(&mut hasher);
    }
    hasher.finish()
}

/// One block's position before scrolling is applied, during a frame.
struct LaidOutBlock {
    buffer: Rc<Buffer>,
    base_top: f32,
    /// Top of the caption/text buffer (below any media).
    buffer_top: f32,
    height: f32,
    line_height: f32,
    media_height: f32,
    media_width: f32,
    media_texture: Option<wgpu::Texture>,
    attachment_id: Option<String>,
    is_empty: bool,
    kind: BlockKind,
    /// Screen x of the text (after indent + prefix).
    left: f32,
    /// Screen x where indent/prefixes begin.
    prefix_left: f32,
}

/// One visual (possibly wrapped) line within a block.
#[derive(Clone, Copy)]
struct VisualLine {
    block_index: usize,
    line_top: f32,
    line_height: f32,
}

/// Where one block landed in the most recent frame (screen coordinates,
/// i.e. after scrolling), used for hit-testing and visual navigation.
struct FrameBlock {
    block_index: usize,
    top: f32,
    height: f32,
    line_height: f32,
    media_height: f32,
    prefix_left: f32,
    attachment_id: Option<String>,
    is_empty: bool,
    kind: BlockKind,
    left: f32,
    buffer: Rc<Buffer>,
}

/// Identity of the cached offscreen scene. The caret is *not* part of
/// the scene — it's drawn fresh on every present.
#[derive(Clone, PartialEq)]
struct SceneKey {
    revision: u64,
    epoch: u64,
    sidebar_version: u64,
    right_version: u64,
    toolbar_version: u64,
    left_width_bits: u32,
    right_width_bits: u32,
    switcher_version: u64,
    database_version: u64,
    slash_version: u64,
    selection: Option<(Cursor, Cursor)>,
    scroll_bits: u32,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    scale_bits: u32,
    ime_hash: u64,
    status_version: u64,
}

/// Rust mirror of the `MediaQuad` struct in `media.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct MediaQuad {
    pos: [f32; 2],
    size: [f32; 2],
    uv_offset: [f32; 2],
    uv_scale: [f32; 2],
}

struct MediaTexture {
    texture: wgpu::Texture,
    width: u32,
    height: u32,
}

/// Rust mirror of the `QuadInstance` struct in `quad.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadInstance {
    pos: [f32; 2],
    size: [f32; 2],
    color: [f32; 4],
}

/// Rust mirror of the `Globals` uniform in `quad.wgsl` (padded to 16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    screen_size: [f32; 2],
    _padding: [f32; 2],
}

/// Global byte offset at which each logical line (split at `\n`) of a
/// shaped buffer starts. Cosmic-text glyph/cursor indexes are
/// line-relative, while block offsets are global (including the `\n`
/// bytes), so conversions between the two go through this table.
/// Derived from layout runs: a logical line's length is the largest
/// glyph end among its (possibly several wrapped) runs.
fn buffer_line_starts(buffer: &Buffer) -> Vec<usize> {
    let mut lens: Vec<usize> = Vec::new();
    for run in buffer.layout_runs() {
        if run.line_i >= lens.len() {
            lens.resize(run.line_i + 1, 0);
        }
        if let Some(last) = run.glyphs.last() {
            lens[run.line_i] = lens[run.line_i].max(last.end);
        }
    }
    let mut starts = Vec::with_capacity(lens.len());
    let mut acc = 0usize;
    for len in &lens {
        starts.push(acc);
        acc += len + 1; // +1 for the '\n' terminating the line
    }
    starts
}

/// Maps a global block byte offset to cosmic-text's (line, line-local
/// index) form using a `buffer_line_starts` table.
fn global_to_line_cursor(offset: usize, starts: &[usize]) -> (usize, usize) {
    if starts.is_empty() {
        return (0, offset);
    }
    let mut line = 0usize;
    for (i, &start) in starts.iter().enumerate() {
        if start <= offset {
            line = i;
        } else {
            break;
        }
    }
    (line, offset - starts[line])
}

/// Hit-tests a shaped buffer, returning the global block byte offset
/// (converting cosmic-text's line-local result).
fn hit_global_offset(buffer: &Buffer, x: f32, y: f32) -> Option<usize> {
    let cursor = buffer.hit(x, y)?;
    let starts = buffer_line_starts(buffer);
    Some(starts.get(cursor.line).copied().unwrap_or(0) + cursor.index)
}

/// Pixel position of the caret for `byte_offset` within a shaped block buffer.
///
/// Returns `(0.0, 0.0)` for an empty block, where the placeholder text is
/// shown but the caret still belongs at the start.
fn compute_cursor_pos(
    buffer: &Buffer,
    byte_offset: usize,
    is_empty: bool,
    after: bool,
) -> (f32, f32) {
    if is_empty {
        return (0.0, 0.0);
    }
    let affinity = if after {
        glyphon::cosmic_text::Affinity::After
    } else {
        glyphon::cosmic_text::Affinity::Before
    };
    let starts = buffer_line_starts(buffer);
    let (line, local) = global_to_line_cursor(byte_offset, &starts);
    buffer
        .cursor_position(&TextCursor::new_with_affinity(line, local, affinity))
        .unwrap_or((0.0, 0.0))
}

/// Screen-size uniform shared by the quad and media pipelines.
fn create_globals(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
    let globals_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Globals Buffer"),
        contents: bytemuck::bytes_of(&Globals {
            screen_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Globals Bind Group Layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                // The WGSL `Globals` struct is 8 bytes; the buffer itself
                // is padded to 16 bytes.
                min_binding_size: NonZeroU64::new(8),
            },
            count: None,
        }],
    });

    let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Globals Bind Group"),
        layout: &globals_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: globals_buffer.as_entire_binding(),
        }],
    });

    (globals_buffer, globals_layout, globals_bind_group)
}

/// Instanced coloured quads (backgrounds, caret, decorations).
fn create_quad_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    globals_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    // Quad pipeline (caret) driven by quad.wgsl.
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Quad Shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("quad.wgsl").into()),
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Quad Pipeline Layout"),
        bind_group_layouts: &[Some(globals_layout)],
        immediate_size: 0,
    });

    let vertex_buffers = [Some(wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<QuadInstance>() as wgpu::BufferAddress,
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
    })];

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Quad Pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &vertex_buffers,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Fullscreen textured-triangle blit of the cached scene texture.
fn create_blit_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout, wgpu::Sampler) {
    // Fullscreen textured-triangle blit of the cached scene.
    let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Blit Shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
    });
    let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Blit Bind Group Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Blit Pipeline Layout"),
        bind_group_layouts: &[Some(&blit_layout)],
        immediate_size: 0,
    });
    let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Blit Sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Blit Pipeline"),
        layout: Some(&blit_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &blit_shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &blit_shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    });

    (blit_pipeline, blit_layout, blit_sampler)
}

/// Textured instanced quads for image/video blocks.
fn create_media_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    blit_layout: &wgpu::BindGroupLayout,
    globals_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    // Textured instanced quads for image/video blocks.
    let media_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Media Shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("media.wgsl").into()),
    });
    let media_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Media Pipeline Layout"),
        bind_group_layouts: &[Some(blit_layout), Some(globals_layout)],
        immediate_size: 0,
    });
    let media_vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<MediaQuad>() as wgpu::BufferAddress,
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
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x2,
            },
        ],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Media Pipeline"),
        layout: Some(&media_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &media_shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(media_vertex_layout)],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &media_shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Inputs for `layout_document` (shared geometry computed by `render`).
struct LayoutCtx {
    base_x: f32,
    column_width: f32,
    content_top: f32,
    show_doc: bool,
}

/// Outputs of `layout_document` consumed by the decoration/text passes.
struct LayoutOutput {
    laid_out: Vec<LaidOutBlock>,
    prefix_buffers: Vec<(Rc<Buffer>, f32, f32)>,
    code_labels: Vec<(Rc<Buffer>, f32, f32)>,
    caret_pos: (f32, f32),
    caret_height: f32,
    scroll: f32,
    view_top: f32,
    view_bottom: f32,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    instance: wgpu::Instance,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    font_system: FontSystem,
    atlas: TextAtlas,
    swash_cache: SwashCache,
    text_renderer: TextRenderer,
    viewport: Viewport,
    quad_pipeline: wgpu::RenderPipeline,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    buffer_cache: HashMap<String, CachedBuffer>,
    prefix_cache: HashMap<(String, u32, u32), Rc<Buffer>>,
    quad_buffer: Option<wgpu::Buffer>,
    quad_capacity: usize,
    caret_buffer: Option<wgpu::Buffer>,
    blit_pipeline: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
    blit_sampler: wgpu::Sampler,
    blit_bind_group: Option<wgpu::BindGroup>,
    media_pipeline: wgpu::RenderPipeline,
    pending_media: HashMap<String, Vec<u8>>,
    media_labels: HashMap<String, String>,
    media_textures: HashMap<String, MediaTexture>,
    media_bind_groups: HashMap<String, wgpu::BindGroup>,
    media_buffer: Option<wgpu::Buffer>,
    media_capacity: usize,
    scene_epoch: u64,
    last_sidebar_hits: Vec<(f32, f32, f32, f32, String)>,
    last_table_hits: Vec<(f32, f32, f32, f32, usize, usize)>,
    last_switcher_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_slash_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_right_hits: Vec<(f32, f32, f32, f32, String)>,
    last_toolbar_hits: Vec<(f32, f32, f32, f32, ToolbarAction)>,
    last_link_hits: Vec<(f32, f32, f32, f32, String)>,
    /// (x, thumb_y, w, thumb_h, track_top, track_h)
    last_scrollbar: Option<(f32, f32, f32, f32, f32, f32)>,
    last_left_divider_x: Option<f32>,
    last_right_divider_x: Option<f32>,
    scene_texture: Option<wgpu::Texture>,
    scene_key: Option<SceneKey>,
    stats_enabled: bool,
    full_frames: u64,
    blit_frames: u64,
    frame_blocks: Vec<FrameBlock>,
    /// Visual lines of the last full frame, cached for Arrow/Page nav.
    frame_lines: Vec<VisualLine>,
    /// Last-access tick per media texture id (LRU eviction).
    media_last_used: HashMap<String, u64>,
    media_tick: u64,
    scroll_offset: f32,
    content_height: f32,
    /// Display scale factor from the OS (1.0, 1.25, 2.0, ...).
    os_scale: f32,
    /// User zoom multiplier (Ctrl+/Ctrl-/Ctrl+0), persisted in settings.
    zoom: f32,
    /// Effective scale: `os_scale * zoom`. All layout/hit-testing is in
    /// logical coordinates; only GPU uploads are scaled.
    scale: f32,
    /// Caret affinity at soft-wrap boundaries: true = after (caret
    /// sticks to the following line when arriving via Right/Down).
    caret_after: bool,
    /// IME composing text shown at the caret (not part of the document).
    ime_preedit: Option<String>,
}

impl Renderer {
    pub fn new(window: Arc<Window>, display_handle: OwnedDisplayHandle) -> Self {
        // Tie the wgpu instance to winit's display connection (Wayland when
        // available, see main()). wgpu needs this to pick the right native
        // presentation platform, notably for EGL on Wayland.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display_handle),
        ));
        let surface = instance
            .create_surface(window.clone())
            .expect("Failed to create wgpu surface");

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .expect("Failed to find a suitable GPU adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Editor Device"),
            ..Default::default()
        }))
        .expect("Failed to create wgpu device");

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let os_scale = (window.scale_factor() as f32).max(0.01);

        let config = surface
            .get_default_config(&adapter, width, height)
            .expect("Surface is not supported by the adapter");
        surface.configure(&device, &config);

        let cache = Cache::new(&device);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, config.format);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let viewport = Viewport::new(&device, &cache);

        let (globals_buffer, globals_layout, globals_bind_group) =
            create_globals(&device, width, height);
        let quad_pipeline = create_quad_pipeline(&device, config.format, &globals_layout);
        let (blit_pipeline, blit_layout, blit_sampler) =
            create_blit_pipeline(&device, config.format);
        let media_pipeline =
            create_media_pipeline(&device, config.format, &blit_layout, &globals_layout);

        Self {
            device,
            queue,
            instance,
            window,
            surface,
            config,
            font_system: FontSystem::new(),
            atlas,
            swash_cache: SwashCache::new(),
            text_renderer,
            viewport,
            quad_pipeline,
            globals_buffer,
            globals_bind_group,
            buffer_cache: HashMap::new(),
            prefix_cache: HashMap::new(),
            quad_buffer: None,
            quad_capacity: 0,
            caret_buffer: None,
            blit_pipeline,
            blit_layout,
            blit_sampler,
            blit_bind_group: None,
            media_pipeline,
            pending_media: HashMap::new(),
            media_labels: HashMap::new(),
            media_textures: HashMap::new(),
            media_bind_groups: HashMap::new(),
            media_buffer: None,
            media_capacity: 0,
            scene_epoch: 0,
            last_sidebar_hits: Vec::new(),
            last_table_hits: Vec::new(),
            last_switcher_hits: Vec::new(),
            last_slash_hits: Vec::new(),
            last_right_hits: Vec::new(),
            last_toolbar_hits: Vec::new(),
            last_link_hits: Vec::new(),
            last_scrollbar: None,
            last_left_divider_x: None,
            last_right_divider_x: None,
            scene_texture: None,
            scene_key: None,
            stats_enabled: std::env::var("RENDER_STATS")
                .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
            full_frames: 0,
            blit_frames: 0,
            frame_blocks: Vec::new(),
            frame_lines: Vec::new(),
            media_last_used: HashMap::new(),
            media_tick: 0,
            scroll_offset: 0.0,
            content_height: 0.0,
            os_scale,
            zoom: 1.0,
            scale: os_scale,
            caret_after: false,
            ime_preedit: None,
        }
    }

    /// Effective scale (OS scale × user zoom).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn logical_width(&self) -> f32 {
        self.config.width as f32 / self.scale
    }

    pub fn logical_height(&self) -> f32 {
        self.config.height as f32 / self.scale
    }

    /// Height available to the document viewport (total height minus
    /// the status bar).
    pub fn view_height(&self) -> f32 {
        (self.logical_height() - STATUS_H).max(100.0)
    }

    /// Updates the OS display scale (window moved to another monitor /
    /// scale-factor change). Invalidates the cached scene.
    pub fn set_os_scale(&mut self, scale_factor: f64) {
        let os_scale = (scale_factor as f32).max(0.01);
        if (os_scale - self.os_scale).abs() < f32::EPSILON {
            return;
        }
        self.os_scale = os_scale;
        self.scale = self.os_scale * self.zoom;
        self.scene_epoch += 1;
        self.clamp_scroll();
    }

    /// Sets the user zoom level (clamped to 0.5..=3.0), applied on top
    /// of the OS scale. Invalidates the cached scene.
    pub fn set_zoom(&mut self, zoom: f32) {
        let zoom = zoom.clamp(0.5, 3.0);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        self.zoom = zoom;
        self.scale = self.os_scale * self.zoom;
        self.scene_epoch += 1;
        self.clamp_scroll();
    }

    /// Sets caret affinity at soft-wrap boundaries.
    pub fn set_caret_after(&mut self, after: bool) {
        self.caret_after = after;
    }

    /// Sets the IME preedit text to render at the caret.
    pub fn set_ime_preedit(&mut self, preedit: Option<String>) {
        self.ime_preedit = preedit.filter(|s| !s.is_empty());
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height - self.view_height()).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
    }

    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    /// Sets the absolute scroll offset (clamped to the valid range).
    pub fn set_scroll(&mut self, offset: f32) {
        self.scroll_offset = offset;
        self.clamp_scroll();
    }

    /// Scrolls by `delta` pixels (positive scrolls the content up).
    pub fn scroll_by(&mut self, delta: f32) {
        self.scroll_offset += delta;
        self.clamp_scroll();
    }

    /// Scrolls by whole lines (positive scrolls the content up).
    pub fn scroll_by_lines(&mut self, lines: f32) {
        self.scroll_by(lines * LINE_HEIGHT);
    }

    /// Number of visual lines in a page: the actual wrapped/heading
    /// lines fitting the viewport in the last frame, minus a 2-line
    /// overlap margin.
    pub fn page_lines(&self) -> i32 {
        if self.frame_blocks.is_empty() {
            return ((self.view_height() / LINE_HEIGHT) as i32 - 2).max(1);
        }
        let view_h = self.view_height();
        let mut count: i32 = 0;
        for block in &self.frame_blocks {
            for run in block.buffer.layout_runs() {
                let y = block.top + block.media_height + run.line_top;
                if y < view_h {
                    count += 1;
                }
            }
            if block.is_empty {
                count += 1;
            }
        }
        (count - 2).max(1)
    }

    /// Scrolls so the caret at unscrolled `caret_top` is comfortably visible.
    fn ensure_caret_visible(&mut self, caret_top: f32, caret_height: f32) {
        let view_height = self.view_height();
        if view_height <= 0.0 {
            return;
        }
        if caret_top < self.scroll_offset + MARGIN_TOP {
            self.scroll_offset = caret_top - MARGIN_TOP;
        } else if caret_top + caret_height > self.scroll_offset + view_height - MARGIN_TOP {
            self.scroll_offset = caret_top + caret_height - (view_height - MARGIN_TOP);
        }
        self.clamp_scroll();
    }

    /// Maps a point in window coordinates to the nearest cursor position
    /// in the last rendered frame.
    pub fn cursor_at_point(&self, x: f32, y: f32) -> Option<Cursor> {
        let frame = self.frame_blocks.first()?;
        let block = if y < frame.top {
            frame
        } else {
            self.frame_blocks
                .iter()
                .find(|b| y >= b.top && y < b.top + b.height)
                .or_else(|| self.frame_blocks.last())?
        };
        if block.is_empty {
            return Some(Cursor {
                block_index: block.block_index,
                byte_offset: 0,
            });
        }
        if block.media_height > 0.0 && y < block.top + block.media_height {
            // Click on the media itself: caret goes to the caption start.
            return Some(Cursor {
                block_index: block.block_index,
                byte_offset: 0,
            });
        }
        let local_x = (x - block.left).max(0.0);
        let local_y = (y - block.top - block.media_height)
            .clamp(0.0, (block.height - block.media_height - 1.0).max(0.0));
        let byte_offset = hit_global_offset(&block.buffer, local_x, local_y).unwrap_or(0);
        Some(Cursor {
            block_index: block.block_index,
            byte_offset,
        })
    }

    /// If the point hits a todo checkbox in the last frame, returns that
    /// block's cursor (at its start).
    pub fn todo_checkbox_at_point(&self, x: f32, y: f32) -> Option<Cursor> {
        for block in &self.frame_blocks {
            if block.kind != BlockKind::Todo {
                continue;
            }
            let checkbox_left = block.left - 32.0;
            if x >= checkbox_left - 4.0
                && x < block.left
                && y >= block.top - 4.0
                && y < block.top + 36.0
            {
                return Some(Cursor {
                    block_index: block.block_index,
                    byte_offset: 0,
                });
            }
        }
        None
    }

    /// Caret position relative to its block's buffer origin.
    fn cursor_local_pos(&self, cursor: Cursor) -> Option<(f32, f32)> {
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.block_index == cursor.block_index)?;
        Some(compute_cursor_pos(
            &block.buffer,
            cursor.byte_offset,
            block.is_empty,
            self.caret_after,
        ))
    }

    fn current_visual_line(&self, cursor: Cursor) -> Option<(usize, f32, f32)> {
        let (cx, cy) = self.cursor_local_pos(cursor)?;
        let idx = self.frame_lines.iter().position(|line| {
            line.block_index == cursor.block_index && (line.line_top - cy).abs() < 0.01
        })?;
        Some((idx, cx, cy))
    }

    /// Moves the cursor by `line_delta` *visual* lines (wrapped lines
    /// included), keeping `goal_x` (block-local) if given. Returns the new
    /// cursor and the x that was used.
    pub fn visual_move_cursor(
        &self,
        cursor: Cursor,
        line_delta: i32,
        goal_x: Option<f32>,
    ) -> Option<(Cursor, f32)> {
        let (idx, cx, _) = self.current_visual_line(cursor)?;
        let lines = &self.frame_lines;
        let used_x = goal_x.unwrap_or(cx);
        let target_idx = (idx as i32 + line_delta).clamp(0, lines.len() as i32 - 1) as usize;
        let VisualLine {
            block_index: target_block,
            line_top: target_top,
            line_height: target_height,
        } = lines[target_idx];

        if target_idx == idx {
            // On the first/last visual line: Up first goes to the line
            // start (Down: line end); pressing again at that boundary
            // crosses into the adjacent block.
            let block = self
                .frame_blocks
                .iter()
                .find(|b| b.block_index == target_block)?;
            if block.is_empty {
                return Some((
                    if line_delta < 0 && target_block > 0 {
                        Cursor {
                            block_index: target_block - 1,
                            byte_offset: usize::MAX,
                        }
                    } else if line_delta > 0 && target_block + 1 < self.frame_blocks.len() {
                        Cursor {
                            block_index: target_block + 1,
                            byte_offset: 0,
                        }
                    } else {
                        cursor
                    },
                    used_x,
                ));
            }
            let offset = if line_delta < 0 {
                hit_global_offset(&block.buffer, 0.0, target_top)
            } else {
                hit_global_offset(&block.buffer, f32::MAX, target_top + target_height / 2.0)
            };
            let offset = offset?;
            if offset != cursor.byte_offset {
                return Some((
                    Cursor {
                        block_index: target_block,
                        byte_offset: offset,
                    },
                    used_x,
                ));
            }
            return Some((
                if line_delta < 0 && target_block > 0 {
                    Cursor {
                        block_index: target_block - 1,
                        byte_offset: usize::MAX,
                    }
                } else if line_delta > 0 && target_block + 1 < self.frame_blocks.len() {
                    Cursor {
                        block_index: target_block + 1,
                        byte_offset: 0,
                    }
                } else {
                    cursor
                },
                used_x,
            ));
        }

        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.block_index == target_block)?;
        if block.is_empty {
            return Some((
                Cursor {
                    block_index: target_block,
                    byte_offset: 0,
                },
                used_x,
            ));
        }
        let local_y = target_top + target_height / 2.0;
        let byte_offset = hit_global_offset(&block.buffer, used_x, local_y)?;
        Some((
            Cursor {
                block_index: target_block,
                byte_offset,
            },
            used_x,
        ))
    }

    /// Start (`end == false`) or end of the visual line the cursor is on.
    pub fn visual_line_boundary(&self, cursor: Cursor, end: bool) -> Option<Cursor> {
        let (idx, _, _) = self.current_visual_line(cursor)?;
        let VisualLine {
            block_index,
            line_top,
            line_height,
        } = self.frame_lines[idx];
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.block_index == block_index)?;
        if block.is_empty {
            return Some(Cursor {
                block_index,
                byte_offset: 0,
            });
        }
        // Find this run within the block's layout runs.
        let run = block
            .buffer
            .layout_runs()
            .find(|r| (r.line_top - line_top).abs() < 0.01)?;
        let line_start = buffer_line_starts(&block.buffer)
            .get(run.line_i)
            .copied()
            .unwrap_or(0);
        let byte_offset = if run.glyphs.is_empty() {
            hit_global_offset(&block.buffer, 0.0, line_top + line_height / 2.0).unwrap_or(0)
        } else if end {
            line_start + run.glyphs.last().unwrap().end
        } else {
            line_start + run.glyphs.first().unwrap().start
        };
        Some(Cursor {
            block_index,
            byte_offset,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.clamp_scroll();
        self.surface.configure(&self.device, &self.config);
        self.queue.write_buffer(
            &self.globals_buffer,
            0,
            bytemuck::bytes_of(&Globals {
                screen_size: [width as f32, height as f32],
                _padding: [0.0, 0.0],
            }),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn scene_key(
        &self,
        doc: &Document,
        sidebar: &SidebarView,
        right: &RightPanelView,
        toolbar: &ToolbarView,
        switcher: Option<&SwitcherView>,
        slash: Option<&SlashView>,
        database: Option<&DatabaseView>,
        status: &StatusView,
    ) -> SceneKey {
        SceneKey {
            revision: doc.revision(),
            epoch: self.scene_epoch,
            sidebar_version: if sidebar.open { sidebar.version } else { 0 },
            right_version: if right.open { right.version } else { 0 },
            toolbar_version: toolbar.version,
            left_width_bits: if sidebar.open {
                sidebar.width.to_bits()
            } else {
                0
            },
            right_width_bits: if right.open { right.width.to_bits() } else { 0 },
            switcher_version: switcher.map_or(0, |s| s.version),
            database_version: database.map_or(0, |d| d.version),
            slash_version: slash.map_or(0, |s| s.version),
            selection: doc.selection_range(),
            scroll_bits: self.scroll_offset.to_bits(),
            width: self.config.width,
            height: self.config.height,
            format: self.config.format,
            scale_bits: self.scale.to_bits(),
            ime_hash: {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                self.ime_preedit.hash(&mut hasher);
                hasher.finish()
            },
            status_version: status.version,
        }
    }

    pub fn right_at_point(&self, x: f32, y: f32) -> Option<String> {
        self.last_right_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, node_id)| node_id.clone())
    }

    pub fn divider_at_point(&self, x: f32) -> Option<PanelSide> {
        if let Some(left_x) = self.last_left_divider_x
            && (x - left_x).abs() <= 5.0
        {
            return Some(PanelSide::Left);
        }
        if let Some(right_x) = self.last_right_divider_x
            && (x - right_x).abs() <= 5.0
        {
            return Some(PanelSide::Right);
        }
        None
    }

    pub fn toolbar_at_point(&self, x: f32, y: f32) -> Option<ToolbarAction> {
        if y >= TOOLBAR_H {
            return None;
        }
        self.last_toolbar_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, action)| *action)
    }

    pub fn slash_at_point(&self, x: f32, y: f32) -> Option<usize> {
        self.last_slash_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, index)| *index)
    }

    pub fn link_at_point(&self, x: f32, y: f32) -> Option<String> {
        self.last_link_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, url)| url.clone())
    }

    /// Determines whether a point is on the document scrollbar track;
    /// returns true if it hits the thumb.
    pub fn scrollbar_at_point(&self, x: f32, y: f32) -> Option<bool> {
        let (track_x, thumb_y, track_w, thumb_h, track_top, track_h) = self.last_scrollbar?;
        if x >= track_x - 4.0
            && x < track_x + track_w + 4.0
            && y >= track_top
            && y < track_top + track_h
        {
            Some(y >= thumb_y && y < thumb_y + thumb_h)
        } else {
            None
        }
    }

    /// Drags the scrollbar thumb so its top is at `thumb_top` (logical
    /// coords, typically the pointer y minus the grab offset).
    pub fn scrollbar_drag_to(&mut self, thumb_top: f32) {
        let Some((_x, _thumb_y, _w, thumb_h, track_top, track_h)) = self.last_scrollbar else {
            return;
        };
        let span = (track_h - thumb_h).max(1.0);
        let fraction = ((thumb_top - track_top) / span).clamp(0.0, 1.0);
        self.scroll_offset = fraction * self.content_height;
        self.clamp_scroll();
    }

    /// Current scrollbar thumb top (logical y), if a scrollbar is shown.
    pub fn scrollbar_thumb_top(&self) -> Option<f32> {
        self.last_scrollbar.map(|(_, thumb_y, _, _, _, _)| thumb_y)
    }

    /// Caret screen position (logical x, y, height) from the last frame.
    pub fn caret_screen_pos(&self, cursor: Cursor) -> Option<(f32, f32, f32)> {
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.block_index == cursor.block_index)?;
        let (cx, cy) = self.cursor_local_pos(cursor)?;
        Some((
            block.left + cx,
            block.top + block.media_height + cy,
            block.line_height,
        ))
    }

    pub fn sidebar_at_point(&self, x: f32, y: f32) -> Option<String> {
        self.last_sidebar_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, node_id)| node_id.clone())
    }

    pub fn switcher_at_point(&self, x: f32, y: f32) -> Option<usize> {
        self.last_switcher_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, index)| *index)
    }

    pub fn table_cell_at_point(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        self.last_table_hits
            .iter()
            .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, row, col)| (*row, *col))
    }

    fn note_frame(&mut self, full: bool) {
        if full {
            self.full_frames += 1;
        } else {
            self.blit_frames += 1;
        }
        if self.stats_enabled {
            let total = self.full_frames + self.blit_frames;
            if total <= 5 || total.is_multiple_of(120) {
                eprintln!(
                    "render stats: full={} blit={}",
                    self.full_frames, self.blit_frames
                );
            }
        }
    }

    fn acquire_frame(&mut self) -> Option<wgpu::SurfaceTexture> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => Some(frame),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.surface.configure(&self.device, &self.config);
                Some(frame)
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                None
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                match self.instance.create_surface(self.window.clone()) {
                    Ok(surface) => {
                        self.surface = surface;
                        self.surface.configure(&self.device, &self.config);
                    }
                    Err(e) => eprintln!("Failed to recreate surface: {e}"),
                }
                None
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => None,
        }
    }

    fn ensure_scene_texture(&mut self) -> wgpu::Texture {
        let needs_new = match &self.scene_texture {
            Some(texture) => {
                texture.width() != self.config.width
                    || texture.height() != self.config.height
                    || texture.format() != self.config.format
            }
            None => true,
        };
        if needs_new {
            self.scene_texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Scene Cache"),
                size: wgpu::Extent3d {
                    width: self.config.width,
                    height: self.config.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }));
            self.scene_key = None;
            self.blit_bind_group = None;
        }
        self.scene_texture.clone().unwrap()
    }

    fn blit_bind_group(&mut self) -> Option<wgpu::BindGroup> {
        if let Some(bind_group) = &self.blit_bind_group {
            return Some(bind_group.clone());
        }
        let texture = self.scene_texture.as_ref()?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Bind Group"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
            ],
        });
        self.blit_bind_group = Some(bind_group.clone());
        Some(bind_group)
    }

    fn write_caret(&mut self, quad: &QuadInstance) {
        if self.caret_buffer.is_none() {
            self.caret_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Caret Buffer"),
                size: std::mem::size_of::<QuadInstance>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.caret_buffer.as_ref().unwrap();
        let scaled = QuadInstance {
            pos: [quad.pos[0] * self.scale, quad.pos[1] * self.scale],
            size: [quad.size[0] * self.scale, quad.size[1] * self.scale],
            color: quad.color,
        };
        self.queue.write_buffer(
            buffer,
            0,
            bytemuck::cast_slice(std::slice::from_ref(&scaled)),
        );
    }

    fn caret_quad_at(&self, cursor: Cursor) -> Option<QuadInstance> {
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.block_index == cursor.block_index)?;
        let (cx, cy) = self.cursor_local_pos(cursor)?;
        Some(QuadInstance {
            pos: [block.left + cx, block.top + cy + 2.0],
            size: [2.0, (block.line_height - 4.0).max(1.0)],
            color: [0.35, 0.65, 1.0, 1.0],
        })
    }

    /// Registers attachment bytes for lazy image decoding and its
    /// display label (original filename).
    pub fn set_media_bytes(&mut self, id: String, filename: String, data: Vec<u8>) {
        self.media_labels.insert(id.clone(), filename);
        self.pending_media.insert(id, data);
    }

    pub fn set_media_label(&mut self, id: &str, label: &str) {
        self.media_labels.insert(id.to_owned(), label.to_owned());
    }

    /// Uploads a decoded video frame; bumps the scene epoch so the
    /// cached scene is re-rendered with the new frame.
    pub fn set_video_frame(&mut self, id: &str, width: u32, height: u32, data: &[u8]) {
        let needs_new = match self.media_textures.get(id) {
            Some(entry) => entry.width != width || entry.height != height,
            None => true,
        };
        if needs_new {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Video Frame"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            self.media_textures.insert(
                id.to_owned(),
                MediaTexture {
                    texture,
                    width,
                    height,
                },
            );
            self.media_bind_groups.remove(id);
            self.touch_media(id);
            self.evict_media_over_budget(id);
        }
        let texture = &self.media_textures.get(id).unwrap().texture;
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.scene_epoch += 1;
    }

    fn touch_media(&mut self, id: &str) {
        self.media_tick += 1;
        self.media_last_used.insert(id.to_owned(), self.media_tick);
    }

    /// Evicts least-recently-used media textures (and their bind groups
    /// / pending bytes) while total GPU bytes exceed the budget.
    fn evict_media_over_budget(&mut self, keep: &str) {
        const BUDGET: u64 = 256 * 1024 * 1024;
        loop {
            let total: u64 = self
                .media_textures
                .values()
                .map(|t| t.width as u64 * t.height as u64 * 4)
                .sum();
            if total <= BUDGET {
                break;
            }
            let victim = self
                .media_last_used
                .iter()
                .filter(|(vid, _)| vid.as_str() != keep && self.media_textures.contains_key(*vid))
                .min_by_key(|(_, tick)| **tick)
                .map(|(vid, _)| vid.clone());
            let Some(victim) = victim else { break };
            self.media_textures.remove(&victim);
            self.media_bind_groups.remove(&victim);
            self.pending_media.remove(&victim);
            self.media_last_used.remove(&victim);
        }
    }

    /// Whether decoded bytes or a texture are already held for `id`.
    pub fn has_media(&self, id: &str) -> bool {
        self.media_textures.contains_key(id) || self.pending_media.contains_key(id)
    }

    pub fn has_media_label(&self, id: &str) -> bool {
        self.media_labels.contains_key(id)
    }

    /// Drops every cached media asset whose id is not in `keep`
    /// (called on page switches).
    pub fn prune_media(&mut self, keep: &HashSet<String>) {
        self.media_textures.retain(|id, _| keep.contains(id));
        self.media_bind_groups.retain(|id, _| keep.contains(id));
        self.pending_media.retain(|id, _| keep.contains(id));
        self.media_labels.retain(|id, _| keep.contains(id));
        self.media_last_used.retain(|id, _| keep.contains(id));
    }

    fn image_texture(&mut self, id: &str) -> Option<(wgpu::Texture, u32, u32)> {
        if let Some(entry) = self.media_textures.get(id) {
            let result = (entry.texture.clone(), entry.width, entry.height);
            self.touch_media(id);
            return Some(result);
        }
        let bytes = self.pending_media.remove(id)?;
        let decoded = image::load_from_memory(&bytes).ok()?.to_rgba8();
        // Display caps at the ~720px column; decode beyond ~2x that is
        // pure memory waste (a 12MP photo is ~48MB at full res).
        const MAX_DIM: u32 = 1440;
        let image = if decoded.width() > MAX_DIM || decoded.height() > MAX_DIM {
            let scale = (MAX_DIM as f32 / decoded.width().max(decoded.height()) as f32).min(1.0);
            let w = (decoded.width() as f32 * scale).round().max(1.0) as u32;
            let h = (decoded.height() as f32 * scale).round().max(1.0) as u32;
            image::imageops::resize(&decoded, w, h, image::imageops::FilterType::Triangle)
        } else {
            decoded
        };
        let (width, height) = (image.width(), image.height());
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Media Image"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &image,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.media_textures.insert(
            id.to_owned(),
            MediaTexture {
                texture: texture.clone(),
                width,
                height,
            },
        );
        self.touch_media(id);
        self.evict_media_over_budget(id);
        Some((texture, width, height))
    }

    fn media_bind_group(&mut self, id: &str) -> Option<wgpu::BindGroup> {
        if let Some(bind_group) = self.media_bind_groups.get(id) {
            return Some(bind_group.clone());
        }
        let entry = self.media_textures.get(id)?;
        let view = entry
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Media Bind Group"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
            ],
        });
        self.media_bind_groups
            .insert(id.to_owned(), bind_group.clone());
        Some(bind_group)
    }

    /// If the point hits a media block's media area, returns its block
    /// index, attachment id and kind.
    pub fn media_at_point(&self, x: f32, y: f32) -> Option<(usize, String, BlockKind)> {
        for block in &self.frame_blocks {
            if !matches!(
                block.kind,
                BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) {
                continue;
            }
            let media_bottom = if block.kind == BlockKind::Image || block.media_height > 0.0 {
                block.top + block.media_height
            } else {
                block.top + block.height
            };
            if x >= block.prefix_left
                && y >= block.top
                && y < media_bottom
                && let Some(id) = &block.attachment_id
            {
                return Some((block.block_index, id.clone(), block.kind));
            }
        }
        None
    }

    /// Presents the cached scene texture plus a fresh caret quad.
    fn present_cached(&mut self, caret: QuadInstance, show_caret: bool) {
        let Some(blit_bind_group) = self.blit_bind_group() else {
            return;
        };
        let Some(frame) = self.acquire_frame() else {
            return;
        };
        self.write_caret(&caret);
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Caret Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blit_pipeline);
            pass.set_bind_group(0, &blit_bind_group, &[]);
            pass.draw(0..3, 0..1);
            if show_caret {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, self.caret_buffer.as_ref().unwrap().slice(..));
                pass.draw(0..6, 0..1);
            }
        }
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        self.note_frame(false);
    }

    /// Shapes every block buffer, stacks them vertically, updates the
    /// frame hit-test/nav caches, and reveals the caret.
    fn layout_document(&mut self, doc: &Document, ctx: &LayoutCtx) -> LayoutOutput {
        let base_x = ctx.base_x;
        let column_width = ctx.column_width;
        let content_top = ctx.content_top;
        let show_doc = ctx.show_doc;
        let cursor = doc.cursor();
        let mut laid_out: Vec<LaidOutBlock> = Vec::with_capacity(doc.blocks().len());
        // (buffer, left, unscrolled top) for bullet/number/todo prefixes.
        let mut prefix_buffers: Vec<(Rc<Buffer>, f32, f32)> = Vec::new();
        let mut code_labels: Vec<(Rc<Buffer>, f32, f32)> = Vec::new();
        let mut caret_pos = (base_x, content_top);
        let mut caret_height = LINE_HEIGHT;
        let mut y_cursor = content_top;
        let mut numbered_counters: HashMap<u32, usize> = HashMap::new();

        // 1. Get a shaped Buffer per block (cached by id + signature +
        //    width) and stack them vertically at unscrolled positions.
        for (idx, block) in doc.blocks().iter().enumerate() {
            let is_active = idx == cursor.block_index;
            let metrics = metrics_for(block.kind);

            // Indent + prefix geometry.
            let prefix_left = base_x + block.level as f32 * LEVEL_INDENT;
            let (prefix_text, prefix_width): (Option<String>, f32) = match block.kind {
                BlockKind::Callout => (Some("\u{1f4a1}".to_owned()), 32.0),
                BlockKind::BulletList => (Some("\u{2022}".to_owned()), 32.0),
                BlockKind::Todo => (
                    Some(
                        if block.checked {
                            "\u{2611}"
                        } else {
                            "\u{2610}"
                        }
                        .to_owned(),
                    ),
                    32.0,
                ),
                BlockKind::NumberedList => {
                    numbered_counters.retain(|lvl, _| *lvl <= block.level);
                    let counter = numbered_counters.entry(block.level).or_insert(0);
                    *counter += 1;
                    let label = format!("{}.", *counter);
                    // Measure the label with the real font so large
                    // numbers never crowd the text, plus a fixed gap.
                    let mut buf = Buffer::new(&mut self.font_system, metrics);
                    buf.set_size(None, None);
                    buf.set_text(
                        &label,
                        &Attrs::new().family(Family::SansSerif),
                        Shaping::Advanced,
                        None,
                    );
                    buf.shape_until_scroll(&mut self.font_system, false);
                    let measured = buf
                        .layout_runs()
                        .next()
                        .map(|run| run.line_w)
                        .unwrap_or(12.0);
                    (Some(label), measured + 14.0)
                }
                BlockKind::Quote => (None, 20.0),
                _ => (None, 0.0),
            };
            if block.kind != BlockKind::NumberedList {
                numbered_counters.clear();
            }
            let text_left = prefix_left + prefix_width;
            let max_width = (base_x + column_width - text_left).max(100.0);

            // Media sizing: images (and playing videos) get a textured
            // area above the caption; audio/video/file get a placeholder
            // row with their filename.
            let media_dims: Option<(wgpu::Texture, u32, u32)> = match block.kind {
                BlockKind::Image => block
                    .attachment_id
                    .as_deref()
                    .and_then(|id| self.image_texture(id)),
                BlockKind::Video => block.attachment_id.as_deref().and_then(|id| {
                    self.media_textures
                        .get(id)
                        .map(|entry| (entry.texture.clone(), entry.width, entry.height))
                }),
                _ => None,
            };
            let (media_texture, media_width, media_height) = match block.kind {
                BlockKind::Image | BlockKind::Video => match &media_dims {
                    Some((texture, iw, ih)) => {
                        let mut w = (*iw as f32).min(max_width);
                        let mut h = w * (*ih as f32).max(1.0) / (*iw as f32).max(1.0);
                        if h > 520.0 {
                            h = 520.0;
                            w = h * (*iw as f32) / (*ih as f32).max(1.0);
                        }
                        (Some(texture.clone()), w, h)
                    }
                    None => (None, max_width, 80.0),
                },
                BlockKind::Audio | BlockKind::File => (None, max_width, 56.0),
                _ => (None, 0.0, 0.0),
            };
            let has_media_texture = media_texture.is_some();
            let media_offset = if block.kind == BlockKind::Image
                || (block.kind == BlockKind::Video && has_media_texture)
            {
                media_height + 8.0
            } else if matches!(
                block.kind,
                BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) {
                // Centre the placeholder label in its row.
                ((media_height - metrics.line_height) / 2.0).max(0.0)
            } else {
                0.0
            };
            let buffer_base_top = y_cursor + media_offset;

            // Display spans: placeholder for the active empty block,
            // filename label for empty audio/video/file blocks,
            // otherwise the block's own segments (empty for dividers).
            let is_placeholder =
                block.is_text_empty() && is_active && block.kind != BlockKind::Divider;
            let placeholder_span;
            let label_span;
            let (display_spans, default_color): (&[InlineSpan], Color) = if is_placeholder {
                let mut span = InlineSpan::new(placeholder_text(block.kind));
                span.color = Some(NamedColor::Gray);
                placeholder_span = span;
                (
                    std::slice::from_ref(&placeholder_span),
                    Color::rgb(110, 115, 125),
                )
            } else if matches!(
                block.kind,
                BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) && block.content.is_empty()
            {
                let label = block
                    .attachment_id
                    .as_deref()
                    .and_then(|id| self.media_labels.get(id))
                    .cloned()
                    .unwrap_or_else(|| match block.kind {
                        BlockKind::Audio => "Audio".to_owned(),
                        BlockKind::Video => "Video".to_owned(),
                        _ => "File".to_owned(),
                    });
                label_span = InlineSpan::new(label);
                (std::slice::from_ref(&label_span), Color::rgb(235, 238, 242))
            } else {
                (&block.content, Color::rgb(235, 238, 242))
            };
            // Cosmic-text emits no layout run for the empty line after a
            // trailing '\n' (Shift+Enter at a block's end), so the block
            // would keep its old height and the caret would fall back to
            // the block origin until text is typed on the new line. A
            // sentinel trailing space forces that last line to exist;
            // real offsets are unaffected (the sentinel is past the end
            // of the block text and cursor clamping absorbs it).
            let mut sentinel_spans: Vec<InlineSpan>;
            let display_spans: &[InlineSpan] = if !is_placeholder
                && display_spans.last().is_some_and(|s| s.text.ends_with('\n'))
            {
                sentinel_spans = display_spans.to_vec();
                sentinel_spans.push(InlineSpan::new(" "));
                &sentinel_spans
            } else {
                display_spans
            };
            let signature = spans_signature(block.kind, display_spans, max_width);

            let buffer: Rc<Buffer> = match self.buffer_cache.get(&block.id) {
                Some(cached) if cached.signature == signature && cached.max_width == max_width => {
                    cached.buffer.clone()
                }
                _ => {
                    let mut buf = Buffer::new(&mut self.font_system, metrics);
                    buf.set_size(Some(max_width), None);
                    let default_attrs =
                        attrs_for_span(&InlineSpan::new(""), block.kind, default_color);
                    let highlighted;
                    let effective_spans: &[InlineSpan] = if block.kind == BlockKind::Code
                        && !is_placeholder
                    {
                        let plain: String = display_spans.iter().map(|s| s.text.as_str()).collect();
                        highlighted = highlight_code_spans(&plain, block.language.as_deref());
                        &highlighted
                    } else {
                        display_spans
                    };
                    buf.set_rich_text(
                        effective_spans.iter().map(|span| {
                            (
                                span.text.as_str(),
                                attrs_for_span(span, block.kind, default_color),
                            )
                        }),
                        &default_attrs,
                        Shaping::Advanced,
                        None,
                    );
                    buf.shape_until_scroll(&mut self.font_system, false);
                    let rc = Rc::new(buf);
                    self.buffer_cache.insert(
                        block.id.clone(),
                        CachedBuffer {
                            signature,
                            max_width,
                            buffer: rc.clone(),
                        },
                    );
                    rc
                }
            };

            if show_doc && let Some(prefix) = &prefix_text {
                let key = (
                    prefix.clone(),
                    metrics.font_size.to_bits(),
                    metrics.line_height.to_bits(),
                );
                let prefix_buffer: Rc<Buffer> = match self.prefix_cache.get(&key) {
                    Some(cached) => cached.clone(),
                    None => {
                        let mut buf = Buffer::new(&mut self.font_system, metrics);
                        buf.set_size(None, None);
                        buf.set_text(
                            prefix,
                            &Attrs::new()
                                .family(Family::SansSerif)
                                .color(Color::rgb(200, 205, 215)),
                            Shaping::Advanced,
                            None,
                        );
                        buf.shape_until_scroll(&mut self.font_system, false);
                        let rc = Rc::new(buf);
                        self.prefix_cache.insert(key, rc.clone());
                        rc
                    }
                };
                prefix_buffers.push((prefix_buffer, prefix_left, y_cursor));
            }

            if show_doc
                && block.kind == BlockKind::Code
                && let Some(lang) = &block.language
            {
                // Language label at the code panel's top-right.
                let key = (format!("lang:{lang}"), 13.0f32.to_bits(), 18.0f32.to_bits());
                let label_buf: Rc<Buffer> = match self.prefix_cache.get(&key) {
                    Some(cached) => cached.clone(),
                    None => {
                        let mut buf = Buffer::new(&mut self.font_system, Metrics::new(13.0, 18.0));
                        buf.set_size(None, None);
                        buf.set_text(
                            lang,
                            &Attrs::new()
                                .family(Family::SansSerif)
                                .color(Color::rgb(130, 140, 155)),
                            Shaping::Advanced,
                            None,
                        );
                        buf.shape_until_scroll(&mut self.font_system, false);
                        let rc = Rc::new(buf);
                        self.prefix_cache.insert(key, rc.clone());
                        rc
                    }
                };
                let w = label_buf
                    .layout_runs()
                    .next()
                    .map(|run| run.line_w)
                    .unwrap_or(0.0);
                let x = base_x + column_width - w - 18.0;
                code_labels.push((label_buf, x, y_cursor - 3.0));
            }

            if is_active {
                let (cx, cy) = compute_cursor_pos(
                    &buffer,
                    cursor.byte_offset,
                    block.is_text_empty(),
                    self.caret_after,
                );
                caret_pos = (text_left + cx, buffer_base_top + cy);
                caret_height = metrics.line_height;
                if block.kind == BlockKind::Divider {
                    // Centre the caret on the divider line itself.
                    caret_pos.1 = buffer_base_top + DIVIDER_HEIGHT / 2.0 - caret_height / 2.0;
                }
            }

            let buffer_height = buffer
                .layout_runs()
                .map(|run| run.line_height)
                .sum::<f32>()
                .max(metrics.line_height);
            let block_height = if block.kind == BlockKind::Divider {
                DIVIDER_HEIGHT
            } else if block.kind == BlockKind::Image
                || (block.kind == BlockKind::Video && has_media_texture)
            {
                media_offset + buffer_height
            } else if matches!(
                block.kind,
                BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) {
                media_height.max(buffer_height)
            } else {
                buffer_height
            };

            laid_out.push(LaidOutBlock {
                buffer,
                base_top: y_cursor,
                buffer_top: buffer_base_top,
                height: block_height,
                line_height: metrics.line_height,
                media_height: media_offset,
                media_width,
                media_texture,
                attachment_id: block.attachment_id.clone(),
                is_empty: block.is_text_empty(),
                kind: block.kind,
                left: text_left,
                prefix_left,
            });
            y_cursor += block_height + BLOCK_GAP;
        }

        self.content_height = (y_cursor - BLOCK_GAP) + MARGIN_TOP;
        self.ensure_caret_visible(caret_pos.1, caret_height);
        let scroll = self.scroll_offset;

        // Remember this frame's layout (screen coordinates) for
        // hit-testing and visual-line navigation.
        self.frame_blocks = laid_out
            .iter()
            .enumerate()
            .map(|(idx, block)| FrameBlock {
                block_index: idx,
                top: block.base_top - scroll,
                height: block.height,
                line_height: block.line_height,
                media_height: block.media_height,
                prefix_left: block.prefix_left,
                attachment_id: block.attachment_id.clone(),
                is_empty: block.is_empty,
                kind: block.kind,
                left: block.left,
                buffer: block.buffer.clone(),
            })
            .collect();
        // Cache visual lines once per full frame (nav keys reuse them
        // instead of re-walking every buffer's runs per keypress).
        self.frame_lines.clear();
        for block in &self.frame_blocks {
            for run in block.buffer.layout_runs() {
                self.frame_lines.push(VisualLine {
                    block_index: block.block_index,
                    line_top: run.line_top,
                    line_height: run.line_height,
                });
            }
        }
        // Viewport band (with margin) for culling decorations and text
        // areas of off-screen blocks.
        let view_top = scroll - 240.0;
        let view_bottom = scroll + self.view_height() + 240.0;

        LayoutOutput {
            laid_out,
            prefix_buffers,
            code_labels,
            caret_pos,
            caret_height,
            scroll,
            view_top,
            view_bottom,
        }
    }

    /// Draws all overlay quads behind the text: toolbar, panel
    /// backgrounds, document decorations (code/callout backgrounds,
    /// selection, links), the database grid, and popup panels
    /// (switcher / slash menu).
    #[allow(clippy::too_many_arguments)]
    fn draw_frame_quads(
        &mut self,
        doc: &Document,
        laid_out: &[LaidOutBlock],
        sidebar: &SidebarView,
        right: &RightPanelView,
        switcher: Option<&SwitcherView>,
        toolbar: &ToolbarView,
        slash: Option<&SlashView>,
        database: Option<&DatabaseView>,
        base_x: f32,
        column_width: f32,
        content_top: f32,
        scroll: f32,
        view_top: f32,
        view_bottom: f32,
        quads: &mut Vec<QuadInstance>,
        media_instances: &mut Vec<MediaQuad>,
        media_draws: &mut Vec<(String, usize)>,
    ) -> Option<(f32, f32, f32, f32)> {
        let show_doc = database.is_none();
        // Top toolbar (full width, above the panels).
        quads.push(QuadInstance {
            pos: [0.0, 0.0],
            size: [self.logical_width(), TOOLBAR_H],
            color: [0.1, 0.11, 0.13, 1.0],
        });
        quads.push(QuadInstance {
            pos: [0.0, TOOLBAR_H - 1.0],
            size: [self.logical_width(), 1.0],
            color: [0.22, 0.24, 0.3, 1.0],
        });
        for (action, bx, bw, _) in toolbar_buttons(self.logical_width()) {
            let active = match action {
                ToolbarAction::ToggleLeft => toolbar.left_open,
                ToolbarAction::ToggleRight => toolbar.right_open,
                _ => false,
            };
            if active {
                quads.push(QuadInstance {
                    pos: [bx, 6.0],
                    size: [bw, TOOLBAR_H - 12.0],
                    color: [0.2, 0.22, 0.28, 1.0],
                });
            }
        }
        // Left panel background + selected row + divider.
        if sidebar.open {
            quads.push(QuadInstance {
                pos: [0.0, TOOLBAR_H],
                size: [sidebar.width, self.logical_height() - TOOLBAR_H],
                color: [0.07, 0.08, 0.1, 1.0],
            });
            for row in &sidebar.rows {
                if row.selected {
                    quads.push(QuadInstance {
                        pos: [0.0, row.y],
                        size: [sidebar.width, SIDEBAR_ROW_H],
                        color: if sidebar.focused {
                            [0.16, 0.22, 0.32, 1.0]
                        } else {
                            [0.12, 0.15, 0.2, 1.0]
                        },
                    });
                }
            }
            quads.push(QuadInstance {
                pos: [sidebar.width, TOOLBAR_H],
                size: [1.0, self.logical_height() - TOOLBAR_H],
                color: [0.3, 0.33, 0.38, 1.0],
            });
        }
        // Right panel background + selected row + divider.
        if right.open {
            let panel_x = self.logical_width() - right.width;
            quads.push(QuadInstance {
                pos: [panel_x, TOOLBAR_H],
                size: [right.width, self.logical_height() - TOOLBAR_H],
                color: [0.07, 0.08, 0.1, 1.0],
            });
            for row in &right.rows {
                if row.selected {
                    quads.push(QuadInstance {
                        pos: [panel_x, row.y],
                        size: [right.width, SIDEBAR_ROW_H],
                        color: if right.focused {
                            [0.16, 0.22, 0.32, 1.0]
                        } else {
                            [0.12, 0.15, 0.2, 1.0]
                        },
                    });
                }
            }
            quads.push(QuadInstance {
                pos: [panel_x, TOOLBAR_H],
                size: [1.0, self.logical_height() - TOOLBAR_H],
                color: [0.3, 0.33, 0.38, 1.0],
            });
        }
        if show_doc {
            for (idx, laid_out) in laid_out.iter().enumerate() {
                if laid_out.base_top + laid_out.height < view_top || laid_out.base_top > view_bottom
                {
                    continue;
                }
                let top_screen = laid_out.buffer_top - scroll;
                if laid_out.kind == BlockKind::Code {
                    // Tinted panel behind the whole code block (with a
                    // slightly lighter 1px border), spanning the column.
                    let bg_x = laid_out.prefix_left - 10.0;
                    let bg_top = laid_out.base_top - scroll - 6.0;
                    let bg_w = (base_x + column_width + 10.0 - bg_x).max(0.0);
                    let bg_h = laid_out.height + 12.0;
                    quads.push(QuadInstance {
                        pos: [bg_x, bg_top],
                        size: [bg_w, bg_h],
                        color: [0.20, 0.23, 0.30, 1.0],
                    });
                    quads.push(QuadInstance {
                        pos: [bg_x + 1.0, bg_top + 1.0],
                        size: [(bg_w - 2.0).max(0.0), (bg_h - 2.0).max(0.0)],
                        color: [0.115, 0.135, 0.185, 1.0],
                    });
                }
                if laid_out.kind == BlockKind::Callout {
                    // Tinted panel + accent bar, like code but warmer.
                    let bg_x = laid_out.prefix_left - 8.0;
                    let bg_top = laid_out.base_top - scroll - 6.0;
                    let bg_w = (base_x + column_width + 8.0 - bg_x).max(0.0);
                    let bg_h = laid_out.height + 12.0;
                    quads.push(QuadInstance {
                        pos: [bg_x, bg_top],
                        size: [bg_w, bg_h],
                        color: [0.10, 0.14, 0.20, 1.0],
                    });
                    quads.push(QuadInstance {
                        pos: [bg_x, bg_top],
                        size: [3.0, bg_h],
                        color: [0.30, 0.50, 0.85, 1.0],
                    });
                }
                if laid_out.kind == BlockKind::Divider {
                    quads.push(QuadInstance {
                        pos: [
                            laid_out.prefix_left,
                            top_screen + laid_out.height / 2.0 - 1.0,
                        ],
                        size: [(base_x + column_width - laid_out.prefix_left).max(0.0), 2.0],
                        color: [0.45, 0.5, 0.6, 1.0],
                    });
                }
                if laid_out.kind == BlockKind::Quote {
                    quads.push(QuadInstance {
                        pos: [laid_out.prefix_left + 2.0, top_screen],
                        size: [3.0, laid_out.height],
                        color: [0.4, 0.52, 0.75, 1.0],
                    });
                }
                if laid_out.media_texture.is_some()
                    && let Some(att_id) = &laid_out.attachment_id
                {
                    media_instances.push(MediaQuad {
                        pos: [laid_out.prefix_left, laid_out.base_top - scroll],
                        size: [laid_out.media_width, laid_out.media_height - 8.0],
                        uv_offset: [0.0, 0.0],
                        uv_scale: [1.0, 1.0],
                    });
                    media_draws.push((att_id.clone(), media_instances.len() - 1));
                }
                // Segment decorations.
                let mut seg_pos = 0usize;
                for span in &doc.blocks()[idx].content {
                    let seg_end = seg_pos + span.text.len();
                    let needs_bg = span.highlight.is_some() || span.code;
                    if needs_bg || span.underline || span.strikethrough || span.link.is_some() {
                        let bg_color = match span.highlight {
                            Some(named) => {
                                let (r, g, b) = palette_rgb(named);
                                Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0])
                            }
                            None if span.code => Some([0.16, 0.19, 0.24, 1.0]),
                            None => None,
                        };
                        for (x, y, w, h) in range_rects(
                            &laid_out.buffer,
                            seg_pos,
                            seg_end,
                            top_screen,
                            laid_out.left,
                        ) {
                            if let Some(color) = bg_color {
                                // Inline code gets a little horizontal
                                // padding so the tint reads as a chip.
                                let (px, pw) = if span.code && span.highlight.is_none() {
                                    (x - 2.5, w + 5.0)
                                } else {
                                    (x, w)
                                };
                                quads.push(QuadInstance {
                                    pos: [px, y + 2.0],
                                    size: [pw, (h - 4.0).max(0.0)],
                                    color,
                                });
                            }
                            if span.underline || span.link.is_some() {
                                quads.push(QuadInstance {
                                    pos: [x, y + h - 4.0],
                                    size: [w, 2.5],
                                    color: span_rgb_f32(span),
                                });
                            }
                            if let Some(url) = &span.link {
                                self.last_link_hits.push((x, y, w, h, url.clone()));
                            }
                            if span.strikethrough {
                                quads.push(QuadInstance {
                                    pos: [x, y + h * 0.55],
                                    size: [w, 2.0],
                                    color: span_rgb_f32(span),
                                });
                            }
                        }
                    }
                    seg_pos = seg_end;
                }
            }
            if let Some((sel_start, sel_end)) = doc.selection_range() {
                for idx in sel_start.block_index..=sel_end.block_index.min(laid_out.len() - 1) {
                    if laid_out[idx].base_top + laid_out[idx].height < view_top
                        || laid_out[idx].base_top > view_bottom
                    {
                        continue;
                    }
                    let next_base_top = laid_out.get(idx + 1).map(|b| b.base_top);
                    let laid_out = &laid_out[idx];
                    // (`usize::MAX` simply clamps to each run's last glyph.)
                    let seg_start = if idx == sel_start.block_index {
                        sel_start.byte_offset
                    } else {
                        0
                    };
                    let seg_end = if idx == sel_end.block_index {
                        sel_end.byte_offset
                    } else {
                        usize::MAX
                    };
                    let top_screen = laid_out.buffer_top - scroll;
                    for (x, y, w, h) in range_rects(
                        &laid_out.buffer,
                        seg_start,
                        seg_end,
                        top_screen,
                        laid_out.left,
                    ) {
                        quads.push(QuadInstance {
                            pos: [x, y],
                            size: [w, h],
                            color: [0.25, 0.45, 0.9, 1.0],
                        });
                    }
                    // Bridge the inter-block gap when the selection
                    // continues into the next block.
                    if idx < sel_end.block_index
                        && let Some(next_top) = next_base_top
                    {
                        let gap_top = laid_out.base_top + laid_out.height - scroll;
                        let gap_h = (next_top - scroll - gap_top).max(0.0);
                        if gap_h > 0.0 {
                            let w = laid_out
                                .buffer
                                .layout_runs()
                                .last()
                                .map(|run| run.line_w)
                                .unwrap_or(0.0);
                            if w > 0.0 {
                                quads.push(QuadInstance {
                                    pos: [laid_out.left, gap_top],
                                    size: [w, gap_h],
                                    color: [0.25, 0.45, 0.9, 1.0],
                                });
                            }
                        }
                    }
                }
            }
        } else if let Some(db) = database {
            // Database grid: header, separators, selected-cell border.
            let col_widths: Vec<f32> = db
                .columns
                .iter()
                .enumerate()
                .map(|(i, _)| if i == 0 { 280.0 } else { 170.0 })
                .collect();
            let total_w: f32 = col_widths.iter().sum();
            let origin_x = base_x - db.scroll_x;
            let header_y = content_top;
            quads.push(QuadInstance {
                pos: [origin_x, header_y],
                size: [total_w, TABLE_HEADER_H],
                color: [0.13, 0.15, 0.19, 1.0],
            });
            quads.push(QuadInstance {
                pos: [origin_x, header_y + TABLE_HEADER_H - 1.0],
                size: [total_w, 1.0],
                color: [0.25, 0.27, 0.32, 1.0],
            });
            let grid_bottom = header_y + TABLE_HEADER_H + db.rows.len() as f32 * TABLE_ROW_H;
            // Vertical column separators.
            let mut sep_x = origin_x;
            for w in &col_widths[..col_widths.len().saturating_sub(1)] {
                sep_x += w;
                quads.push(QuadInstance {
                    pos: [sep_x, header_y],
                    size: [1.0, grid_bottom - header_y],
                    color: [0.2, 0.21, 0.24, 1.0],
                });
            }
            // Horizontal row separators.
            for i in 0..db.rows.len() {
                let y = header_y + TABLE_HEADER_H + (i as f32 + 1.0) * TABLE_ROW_H;
                quads.push(QuadInstance {
                    pos: [origin_x, y],
                    size: [total_w, 1.0],
                    color: [0.17, 0.18, 0.21, 1.0],
                });
            }
            // Selected-cell border.
            let (sel_row, sel_col) = db.selected;
            if sel_row < db.rows.len() && sel_col < col_widths.len() {
                let cell_x = origin_x + col_widths[..sel_col].iter().sum::<f32>();
                let cell_y = header_y + TABLE_HEADER_H + sel_row as f32 * TABLE_ROW_H;
                let border = [0.35, 0.6, 1.0, 1.0];
                quads.push(QuadInstance {
                    pos: [cell_x, cell_y],
                    size: [col_widths[sel_col], 3.0],
                    color: border,
                });
                quads.push(QuadInstance {
                    pos: [cell_x, cell_y + TABLE_ROW_H - 3.0],
                    size: [col_widths[sel_col], 3.0],
                    color: border,
                });
                quads.push(QuadInstance {
                    pos: [cell_x, cell_y],
                    size: [3.0, TABLE_ROW_H],
                    color: border,
                });
                quads.push(QuadInstance {
                    pos: [cell_x + col_widths[sel_col] - 3.0, cell_y],
                    size: [3.0, TABLE_ROW_H],
                    color: border,
                });
            }
        }
        if let Some(sw) = switcher {
            let panel_w = 560.0f32.min(self.logical_width() - 16.0).max(200.0);
            let panel_x = ((self.logical_width() - panel_w) / 2.0).max(8.0);
            let panel_y = 80.0;
            let panel_h = 44.0 + sw.rows.len() as f32 * 28.0 + 12.0;
            quads.push(QuadInstance {
                pos: [panel_x, panel_y],
                size: [panel_w, panel_h],
                color: [0.09, 0.11, 0.15, 1.0],
            });
            if sw.selected < sw.rows.len() {
                quads.push(QuadInstance {
                    pos: [panel_x, panel_y + 44.0 + sw.selected as f32 * 28.0],
                    size: [panel_w, 28.0],
                    color: [0.2, 0.28, 0.42, 1.0],
                });
            }
        }
        // Slash-command popup, anchored at the caret.
        let mut slash_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(sw) = slash {
            let panel_w = 280.0f32.min(self.logical_width() - 16.0).max(180.0);
            let panel_h = 48.0 + sw.rows.len() as f32 * 28.0;
            let (caret_x, caret_y, caret_h) =
                self.caret_screen_pos(doc.cursor())
                    .unwrap_or((base_x, content_top, LINE_HEIGHT));
            let x = caret_x.clamp(8.0, (self.logical_width() - panel_w - 8.0).max(8.0));
            let mut y = caret_y + caret_h + 4.0;
            if y + panel_h > self.logical_height() - STATUS_H - 8.0 {
                y = (caret_y - panel_h - 4.0).max(TOOLBAR_H + 4.0);
            }
            slash_rect = Some((x, y, panel_w, panel_h));
            quads.push(QuadInstance {
                pos: [x, y],
                size: [panel_w, panel_h],
                color: [0.09, 0.11, 0.15, 1.0],
            });
            if sw.selected < sw.rows.len() {
                quads.push(QuadInstance {
                    pos: [x, y + 40.0 + sw.selected as f32 * 28.0],
                    size: [panel_w, 28.0],
                    color: [0.2, 0.28, 0.42, 1.0],
                });
            }
        }
        slash_rect
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        doc: &Document,
        sidebar: &SidebarView,
        right: &RightPanelView,
        toolbar: &ToolbarView,
        switcher: Option<&SwitcherView>,
        slash: Option<&SlashView>,
        database: Option<&DatabaseView>,
        status: &StatusView,
    ) {
        let show_doc = database.is_none();
        let sidebar_width = if sidebar.open { sidebar.width } else { 0.0 };
        let right_width = if right.open { right.width } else { 0.0 };
        // Fast path: the scene is unchanged since the last full render
        // (same revision/selection/scroll/size/views), so just blit the
        // cached scene texture and draw the caret where it is now.
        let key = self.scene_key(
            doc, sidebar, right, toolbar, switcher, slash, database, status,
        );
        if self.scene_texture.is_some()
            && self.scene_key == Some(key.clone())
            && let Some(caret) = self.caret_quad_at(doc.cursor())
        {
            let before = self.scroll_offset;
            self.ensure_caret_visible(caret.pos[1] - 2.0 + before, caret.size[1] + 4.0);
            if self.scroll_offset == before {
                self.present_cached(caret, show_doc);
                return;
            }
            // Scrolling was needed to reveal the caret: fall through
            // to a full render at the new scroll offset.
        }
        let content_top = TOOLBAR_H + MARGIN_TOP;
        // Centered document column within the space between panels.
        let avail_w = (self.logical_width() - sidebar_width - right_width).max(200.0);
        let column_width = 720.0f32.min((avail_w - 2.0 * MARGIN_LEFT).max(100.0));
        let base_x = sidebar_width + ((avail_w - column_width) / 2.0).max(MARGIN_LEFT);
        self.last_left_divider_x = sidebar.open.then_some(sidebar.width);
        self.last_right_divider_x = right.open.then_some(self.logical_width() - right.width);
        self.viewport.update(
            &self.queue,
            Resolution {
                width: self.config.width,
                height: self.config.height,
            },
        );

        // Drop cached buffers for blocks that no longer exist.
        let live_ids: HashSet<&str> = doc.blocks().iter().map(|b| b.id.as_str()).collect();
        self.buffer_cache
            .retain(|id, _| live_ids.contains(id.as_str()));

        let layout = self.layout_document(
            doc,
            &LayoutCtx {
                base_x,
                column_width,
                content_top,
                show_doc,
            },
        );
        let laid_out = layout.laid_out;
        let prefix_buffers = layout.prefix_buffers;
        let code_labels = layout.code_labels;
        let caret_pos = layout.caret_pos;
        let caret_height = layout.caret_height;
        let scroll = layout.scroll;
        let view_top = layout.view_top;
        let view_bottom = layout.view_bottom;

        // 2. Inline decorations (highlight/code backgrounds, underline,
        //    strikethrough), selection highlights, quote bars, dividers,
        //    then the caret. All are drawn behind the text.
        let mut quads: Vec<QuadInstance> = Vec::new();
        let mut media_instances: Vec<MediaQuad> = Vec::new();
        let mut media_draws: Vec<(String, usize)> = Vec::new();
        self.last_link_hits.clear();
        let slash_rect = self.draw_frame_quads(
            doc,
            &laid_out,
            sidebar,
            right,
            switcher,
            toolbar,
            slash,
            database,
            base_x,
            column_width,
            content_top,
            scroll,
            view_top,
            view_bottom,
            &mut quads,
            &mut media_instances,
            &mut media_draws,
        );

        // Document scrollbar in the center pane's right edge.
        {
            let track_x = self.logical_width() - right_width - 12.0;
            let track_w = 6.0;
            let track_top = content_top + 8.0;
            let track_h = (self.view_height() - track_top - 8.0).max(0.0);
            let view_h = self.view_height() - content_top;
            if self.content_height > view_h && track_h > 0.0 {
                let thumb_h = (view_h * view_h / self.content_height).clamp(32.0, track_h);
                let thumb_y = track_top
                    + (self.scroll_offset / self.content_height * (track_h - thumb_h))
                        .clamp(0.0, track_h - thumb_h);
                quads.push(QuadInstance {
                    pos: [track_x, track_top],
                    size: [track_w, track_h],
                    color: [0.16, 0.17, 0.19, 1.0],
                });
                quads.push(QuadInstance {
                    pos: [track_x, thumb_y],
                    size: [track_w, thumb_h],
                    color: [0.45, 0.48, 0.55, 1.0],
                });
                self.last_scrollbar =
                    Some((track_x, thumb_y, track_w, thumb_h, track_top, track_h));
            } else {
                self.last_scrollbar = None;
            }
        }
        // Bottom status bar (background; text is added via extra_specs).
        {
            let bar_y = self.logical_height() - STATUS_H;
            quads.push(QuadInstance {
                pos: [0.0, bar_y],
                size: [self.logical_width(), STATUS_H],
                color: [0.13, 0.14, 0.17, 1.0],
            });
            quads.push(QuadInstance {
                pos: [0.0, bar_y],
                size: [self.logical_width(), 1.0],
                color: [0.28, 0.31, 0.38, 1.0],
            });
        }
        // The caret is not baked into the cached scene; it's drawn fresh
        // in the present pass below.

        // Layout is logical; GPU quads are physical.
        if self.scale != 1.0 {
            for quad in &mut quads {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for media in &mut media_instances {
                media.pos = [media.pos[0] * self.scale, media.pos[1] * self.scale];
                media.size = [media.size[0] * self.scale, media.size[1] * self.scale];
            }
        }

        // Reuse one quad vertex buffer, growing it only when needed.
        let quad_buffer = if quads.is_empty() {
            None
        } else {
            let needed = quads.len() * std::mem::size_of::<QuadInstance>();
            if self.quad_buffer.is_none() || self.quad_capacity < needed {
                self.quad_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Quad Buffer"),
                    size: needed as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.quad_capacity = needed;
            }
            let buffer = self.quad_buffer.as_ref().unwrap();
            self.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&quads));
            self.quad_buffer.clone()
        };

        // Reuse one media instance buffer, growing it only when needed.
        let media_buffer_handle = if media_instances.is_empty() {
            None
        } else {
            let needed = media_instances.len() * std::mem::size_of::<MediaQuad>();
            if self.media_buffer.is_none() || self.media_capacity < needed {
                self.media_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Media Instance Buffer"),
                    size: needed as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.media_capacity = needed;
            }
            let buffer = self.media_buffer.as_ref().unwrap();
            self.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&media_instances));
            self.media_buffer.clone()
        };

        // 3. Pass all block buffers (and prefix buffers) as TextAreas.
        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: self.config.width as i32,
            bottom: ((self.logical_height() - STATUS_H) * self.scale) as i32,
        };
        let mut text_areas: Vec<TextArea> = if show_doc {
            let mut areas: Vec<TextArea> = laid_out
                .iter()
                .filter(|block| {
                    block.base_top + block.height >= view_top && block.base_top <= view_bottom
                })
                .map(|block| TextArea {
                    buffer: &block.buffer,
                    left: block.left * self.scale,
                    top: (block.buffer_top - scroll) * self.scale,
                    scale: self.scale,
                    bounds,
                    default_color: Color::rgb(235, 238, 242),
                    custom_glyphs: &[],
                })
                .collect();
            areas.extend(
                prefix_buffers
                    .iter()
                    .filter(|(_, _, base_top)| {
                        *base_top >= view_top - 40.0 && *base_top <= view_bottom
                    })
                    .map(|(buf, left, base_top)| TextArea {
                        buffer: buf,
                        left: *left * self.scale,
                        top: (base_top - scroll) * self.scale,
                        scale: self.scale,
                        bounds,
                        default_color: Color::rgb(200, 205, 215),
                        custom_glyphs: &[],
                    }),
            );
            areas.extend(
                code_labels
                    .iter()
                    .filter(|(_, _, top)| *top >= view_top - 40.0 && *top <= view_bottom)
                    .map(|(buf, left, top)| TextArea {
                        buffer: buf,
                        left: *left * self.scale,
                        top: (*top - scroll) * self.scale,
                        scale: self.scale,
                        bounds,
                        default_color: Color::rgb(130, 140, 155),
                        custom_glyphs: &[],
                    }),
            );
            areas
        } else {
            Vec::new()
        };
        // Extra ephemeral buffers (table cells, sidebar rows, switcher
        // rows): collect them (behind Rc) first, then build TextAreas.
        let mut extra_specs: Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)> = Vec::new();

        if let Some(db) = database {
            self.last_table_hits.clear();
            let col_widths: Vec<f32> = db
                .columns
                .iter()
                .enumerate()
                .map(|(i, _)| if i == 0 { 280.0 } else { 170.0 })
                .collect();
            let origin_x = base_x - db.scroll_x;
            let make_cell = |font_system: &mut FontSystem,
                             text: &str,
                             bold: bool,
                             color: Color,
                             width: f32|
             -> Buffer {
                let mut buf = Buffer::new(font_system, Metrics::new(16.0, 22.0));
                buf.set_size(Some(width.max(10.0)), Some(TABLE_ROW_H));
                let mut attrs = Attrs::new().family(Family::SansSerif).color(color);
                if bold {
                    attrs = attrs.weight(Weight::BOLD);
                }
                buf.set_text(text, &attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(font_system, false);
                buf
            };
            let mut x = origin_x;
            for (c, label) in db.columns.iter().enumerate() {
                let w = col_widths[c];
                if x + w >= base_x && x <= self.logical_width() {
                    extra_specs.push((
                        Rc::new(make_cell(
                            &mut self.font_system,
                            label,
                            true,
                            Color::rgb(220, 225, 235),
                            w - 16.0,
                        )),
                        x + 8.0,
                        content_top + 7.0,
                        TextBounds {
                            left: x as i32,
                            top: content_top as i32,
                            right: (x + w) as i32,
                            bottom: (content_top + TABLE_HEADER_H) as i32,
                        },
                        Color::rgb(220, 225, 235),
                    ));
                }
                x += w;
            }
            for (r, row) in db.rows.iter().enumerate() {
                let y = content_top + TABLE_HEADER_H + r as f32 * TABLE_ROW_H - db.scroll_y;
                if y + TABLE_ROW_H < content_top + TABLE_HEADER_H || y > self.logical_height() {
                    continue;
                }
                let mut x = origin_x;
                for (c, value) in row.iter().enumerate() {
                    let w = col_widths[c];
                    if x + w >= base_x && x <= self.logical_width() {
                        self.last_table_hits.push((x, y, w, TABLE_ROW_H, r, c));
                        let display = if db.selected == (r, c)
                            && let Some(editing) = &db.editing
                        {
                            editing.clone()
                        } else {
                            value.clone()
                        };
                        extra_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                &display,
                                c == 0,
                                Color::rgb(235, 238, 242),
                                w - 16.0,
                            )),
                            x + 8.0,
                            y + 7.0,
                            TextBounds {
                                left: x as i32,
                                top: y as i32,
                                right: (x + w) as i32,
                                bottom: (y + TABLE_ROW_H) as i32,
                            },
                            Color::rgb(235, 238, 242),
                        ));
                    }
                    x += w;
                }
            }
        }

        if sidebar.open {
            self.last_sidebar_hits.clear();
            for row in &sidebar.rows {
                self.last_sidebar_hits.push((
                    0.0,
                    row.y,
                    sidebar.width,
                    SIDEBAR_ROW_H,
                    row.node_id.clone(),
                ));
                let mut buf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                buf.set_size(None, None);
                let mut attrs = Attrs::new()
                    .family(Family::SansSerif)
                    .color(if row.selected {
                        Color::rgb(240, 243, 248)
                    } else {
                        Color::rgb(170, 178, 190)
                    });
                if row.selected {
                    attrs = attrs.weight(Weight::BOLD);
                }
                buf.set_text(&row.label, &attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(&mut self.font_system, false);
                extra_specs.push((
                    Rc::new(buf),
                    10.0 + row.depth as f32 * 16.0,
                    row.y + 3.0,
                    TextBounds {
                        left: 0,
                        top: row.y as i32,
                        right: sidebar.width as i32,
                        bottom: (row.y + SIDEBAR_ROW_H) as i32,
                    },
                    Color::rgb(200, 205, 215),
                ));
            }
        }

        if let Some(sw) = switcher {
            self.last_switcher_hits.clear();
            let panel_w = 560.0f32.min(self.logical_width() - 16.0).max(200.0);
            let panel_x = ((self.logical_width() - panel_w) / 2.0).max(8.0);
            let panel_y = 80.0;
            let query_text = if sw.query.is_empty() {
                "Type to search pages…".to_owned()
            } else {
                sw.query.clone()
            };
            let mut query_buf = Buffer::new(&mut self.font_system, Metrics::new(17.0, 24.0));
            query_buf.set_size(Some(panel_w - 32.0), None);
            query_buf.set_text(
                &query_text,
                &Attrs::new()
                    .family(Family::SansSerif)
                    .color(if sw.query.is_empty() {
                        Color::rgb(120, 130, 145)
                    } else {
                        Color::rgb(240, 243, 248)
                    }),
                Shaping::Advanced,
                None,
            );
            query_buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(query_buf),
                panel_x + 16.0,
                panel_y + 10.0,
                TextBounds {
                    left: panel_x as i32,
                    top: panel_y as i32,
                    right: (panel_x + panel_w) as i32,
                    bottom: (panel_y + 44.0) as i32,
                },
                Color::rgb(240, 243, 248),
            ));
            for (i, label) in sw.rows.iter().enumerate() {
                let y = panel_y + 44.0 + i as f32 * 28.0;
                self.last_switcher_hits.push((panel_x, y, panel_w, 28.0, i));
                let mut buf = Buffer::new(&mut self.font_system, Metrics::new(16.0, 24.0));
                buf.set_size(Some(panel_w - 32.0), None);
                let mut attrs = Attrs::new()
                    .family(Family::SansSerif)
                    .color(if i == sw.selected {
                        Color::rgb(240, 243, 248)
                    } else {
                        Color::rgb(175, 183, 195)
                    });
                if i == sw.selected {
                    attrs = attrs.weight(Weight::BOLD);
                }
                buf.set_text(label, &attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(&mut self.font_system, false);
                extra_specs.push((
                    Rc::new(buf),
                    panel_x + 16.0,
                    y + 4.0,
                    TextBounds {
                        left: panel_x as i32,
                        top: y as i32,
                        right: (panel_x + panel_w) as i32,
                        bottom: (y + 28.0) as i32,
                    },
                    Color::rgb(200, 205, 215),
                ));
            }
        }

        if right.open {
            let panel_x = self.logical_width() - right.width;
            self.last_right_hits.clear();
            for row in &right.rows {
                self.last_right_hits.push((
                    panel_x,
                    row.y,
                    right.width,
                    SIDEBAR_ROW_H,
                    row.node_id.clone(),
                ));
                let mut row_buf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                row_buf.set_size(None, None);
                let mut attrs = Attrs::new()
                    .family(Family::SansSerif)
                    .color(if row.selected {
                        Color::rgb(240, 243, 248)
                    } else {
                        Color::rgb(170, 178, 190)
                    });
                if row.selected {
                    attrs = attrs.weight(Weight::BOLD);
                }
                row_buf.set_text(&row.label, &attrs, Shaping::Advanced, None);
                row_buf.shape_until_scroll(&mut self.font_system, false);
                extra_specs.push((
                    Rc::new(row_buf),
                    panel_x + 10.0 + row.depth as f32 * 16.0,
                    row.y + 3.0,
                    TextBounds {
                        left: panel_x as i32,
                        top: row.y as i32,
                        right: self.logical_width() as i32,
                        bottom: (row.y + SIDEBAR_ROW_H) as i32,
                    },
                    Color::rgb(200, 205, 215),
                ));
            }
        }

        // Toolbar buttons.
        self.last_toolbar_hits.clear();
        for (action, bx, bw, label) in toolbar_buttons(self.logical_width()) {
            self.last_toolbar_hits
                .push((bx, 6.0, bw, TOOLBAR_H - 12.0, action));
            let enabled = match action {
                ToolbarAction::Back => toolbar.can_back,
                ToolbarAction::Forward => toolbar.can_forward,
                _ => true,
            };
            let color = if enabled {
                Color::rgb(235, 238, 242)
            } else {
                Color::rgb(110, 115, 125)
            };
            let mut buf = Buffer::new(&mut self.font_system, Metrics::new(16.0, 22.0));
            buf.set_size(Some(bw), None);
            buf.set_text(
                label,
                &Attrs::new().family(Family::SansSerif).color(color),
                Shaping::Advanced,
                None,
            );
            buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(buf),
                bx + 8.0,
                9.0,
                TextBounds {
                    left: bx as i32,
                    top: TOOLBAR_H as i32,
                    right: (bx + bw) as i32,
                    bottom: TOOLBAR_H as i32,
                },
                color,
            ));
        }

        // Slash-command popup text.
        self.last_slash_hits.clear();
        if let (Some(sw), Some((px, py, pw, _ph))) = (slash, slash_rect) {
            let query_text = format!("/{}", sw.query);
            let mut query_buf = Buffer::new(&mut self.font_system, Metrics::new(17.0, 24.0));
            query_buf.set_size(Some(pw - 24.0), None);
            query_buf.set_text(
                &query_text,
                &Attrs::new()
                    .family(Family::SansSerif)
                    .color(Color::rgb(240, 243, 248)),
                Shaping::Advanced,
                None,
            );
            query_buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(query_buf),
                px + 12.0,
                py + 10.0,
                TextBounds {
                    left: px as i32,
                    top: py as i32,
                    right: (px + pw) as i32,
                    bottom: (py + 40.0) as i32,
                },
                Color::rgb(240, 243, 248),
            ));
            for (i, label) in sw.rows.iter().enumerate() {
                let y = py + 40.0 + i as f32 * 28.0;
                self.last_slash_hits.push((px, y, pw, 28.0, i));
                let mut buf = Buffer::new(&mut self.font_system, Metrics::new(16.0, 24.0));
                buf.set_size(Some(pw - 24.0), None);
                let mut attrs = Attrs::new()
                    .family(Family::SansSerif)
                    .color(if i == sw.selected {
                        Color::rgb(240, 243, 248)
                    } else {
                        Color::rgb(175, 183, 195)
                    });
                if i == sw.selected {
                    attrs = attrs.weight(Weight::BOLD);
                }
                buf.set_text(label, &attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(&mut self.font_system, false);
                extra_specs.push((
                    Rc::new(buf),
                    px + 12.0,
                    y + 4.0,
                    TextBounds {
                        left: px as i32,
                        top: y as i32,
                        right: (px + pw) as i32,
                        bottom: (y + 28.0) as i32,
                    },
                    Color::rgb(200, 205, 215),
                ));
            }
        }

        // Status bar text (left/right aligned within the bottom bar).
        {
            let bar_top = self.logical_height() - STATUS_H;
            let status_metrics = Metrics::new(14.0, 20.0);
            let status_bounds = TextBounds {
                left: 0,
                top: bar_top as i32,
                right: self.logical_width() as i32,
                bottom: self.logical_height() as i32,
            };
            let mut left_buf = Buffer::new(&mut self.font_system, status_metrics);
            left_buf.set_size(None, None);
            left_buf.set_text(
                &status.left,
                &Attrs::new()
                    .family(Family::SansSerif)
                    .color(Color::rgb(170, 178, 190)),
                Shaping::Advanced,
                None,
            );
            left_buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(left_buf),
                10.0,
                bar_top + 3.0,
                status_bounds,
                Color::rgb(170, 178, 190),
            ));
            let mut right_buf = Buffer::new(&mut self.font_system, status_metrics);
            right_buf.set_size(None, None);
            right_buf.set_text(
                &status.right,
                &Attrs::new()
                    .family(Family::SansSerif)
                    .color(Color::rgb(170, 178, 190)),
                Shaping::Advanced,
                None,
            );
            right_buf.shape_until_scroll(&mut self.font_system, false);
            let right_w = right_buf
                .layout_runs()
                .next()
                .map(|run| run.line_w)
                .unwrap_or(0.0);
            extra_specs.push((
                Rc::new(right_buf),
                self.logical_width() - right_w - 10.0,
                bar_top + 3.0,
                status_bounds,
                Color::rgb(170, 178, 190),
            ));
        }

        // IME preedit text at the caret (not part of the document).
        if show_doc && let Some(preedit) = &self.ime_preedit {
            let kind = doc.blocks()[doc.cursor().block_index].kind;
            let mut buf = Buffer::new(&mut self.font_system, metrics_for(kind));
            buf.set_size(None, None);
            buf.set_text(
                preedit,
                &Attrs::new()
                    .family(Family::SansSerif)
                    .color(Color::rgb(235, 238, 242))
                    .underline(glyphon::cosmic_text::UnderlineStyle::Single),
                Shaping::Advanced,
                None,
            );
            buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(buf),
                caret_pos.0,
                caret_pos.1 - scroll,
                TextBounds {
                    left: 0,
                    top: 0,
                    right: self.logical_width() as i32,
                    bottom: self.logical_height() as i32,
                },
                Color::rgb(235, 238, 242),
            ));
        }

        let scale = self.scale;
        text_areas.extend(
            extra_specs
                .iter()
                .map(|(buf, left, top, bounds, color)| TextArea {
                    buffer: buf,
                    left: *left * scale,
                    top: *top * scale,
                    scale,
                    bounds: TextBounds {
                        left: (bounds.left as f32 * scale) as i32,
                        top: (bounds.top as f32 * scale) as i32,
                        right: (bounds.right as f32 * scale) as i32,
                        bottom: (bounds.bottom as f32 * scale) as i32,
                    },
                    default_color: *color,
                    custom_glyphs: &[],
                }),
        );

        self.text_renderer
            .prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                text_areas,
                &mut self.swash_cache,
            )
            .expect("Failed to prepare text");

        let Some(frame) = self.acquire_frame() else {
            return;
        };
        let scene_texture = self.ensure_scene_texture();
        let scene_view = scene_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            // Full scene (decorations + text, no caret) into the cache.
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scene_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.098,
                            g: 0.098,
                            b: 0.098,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some(quad_buffer) = &quad_buffer {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, quad_buffer.slice(..));
                pass.draw(0..6, 0..quads.len() as u32);
            }

            self.text_renderer
                .render(&self.atlas, &self.viewport, &mut pass)
                .expect("Failed to render text");

            if let Some(media_buffer) = &media_buffer_handle {
                let stride = std::mem::size_of::<MediaQuad>() as u64;
                for (att_id, instance_idx) in &media_draws {
                    let Some(bind_group) = self.media_bind_group(att_id) else {
                        continue;
                    };
                    pass.set_pipeline(&self.media_pipeline);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.set_bind_group(1, &self.globals_bind_group, &[]);
                    pass.set_vertex_buffer(
                        0,
                        media_buffer.slice(
                            (*instance_idx as u64 * stride)..((*instance_idx as u64 + 1) * stride),
                        ),
                    );
                    pass.draw(0..6, 0..1);
                }
            }
        }

        let blit_bind_group = self.blit_bind_group();

        let caret = QuadInstance {
            pos: [caret_pos.0, caret_pos.1 - scroll + 2.0],
            size: [2.0, (caret_height - 4.0).max(1.0)],
            color: [0.35, 0.65, 1.0, 1.0],
        };
        self.write_caret(&caret);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Caret Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(blit_bind_group) = &blit_bind_group {
                pass.set_pipeline(&self.blit_pipeline);
                pass.set_bind_group(0, blit_bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            if show_doc {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, self.caret_buffer.as_ref().unwrap().slice(..));
                pass.draw(0..6, 0..1);
            }
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        self.scene_key = Some(self.scene_key(
            doc, sidebar, right, toolbar, switcher, slash, database, status,
        ));
        self.note_frame(true);
        self.atlas.trim();
    }
}

#[cfg(test)]
mod multiline_tests {
    use super::*;

    fn shaped(text: &str) -> Buffer {
        let mut fs = FontSystem::new();
        let mut buf = Buffer::new(&mut fs, Metrics::new(22.0, 30.0));
        buf.set_size(Some(400.0), None);
        buf.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buf.shape_until_scroll(&mut fs, false);
        buf
    }

    #[test]
    fn line_starts_and_global_conversion() {
        let buf = shaped("ab\ncde");
        assert_eq!(buffer_line_starts(&buf), vec![0, 3]);
        assert_eq!(global_to_line_cursor(0, &[0, 3]), (0, 0));
        assert_eq!(global_to_line_cursor(2, &[0, 3]), (0, 2)); // the '\n'
        assert_eq!(global_to_line_cursor(3, &[0, 3]), (1, 0));
        assert_eq!(global_to_line_cursor(6, &[0, 3]), (1, 3));

        // Empty middle line and trailing newline.
        let buf = shaped("a\n\nb\n");
        assert_eq!(buffer_line_starts(&buf), vec![0, 2, 3, 5]);
    }

    #[test]
    fn multiline_caret_and_hit_are_global() {
        let buf = shaped("ab\ncde");
        // Caret on the second line resolves to that line's top (30px),
        // not the (0,0) fallback, for both affinities.
        let (x, y) = compute_cursor_pos(&buf, 4, false, true);
        assert!(x > 0.0 && (y - 30.0).abs() < 0.01, "got ({x}, {y})");
        let (x, y) = compute_cursor_pos(&buf, 3, false, false);
        assert!(
            (x).abs() < 0.01 && (y - 30.0).abs() < 0.01,
            "got ({x}, {y})"
        );
        // Hit on line 2 converts back to a global offset (>= 3).
        let off = hit_global_offset(&buf, 1.0, 45.0).expect("hit");
        assert!(off >= 3, "hit offset {off} should be on line 2");
        let off0 = hit_global_offset(&buf, 1.0, 5.0).expect("hit");
        assert!(off0 < 3, "hit offset {off0} should be on line 1");
    }

    #[test]
    fn trailing_newline_sentinel_line() {
        // Regression: Shift+Enter at a block's end leaves a trailing
        // '\n'; cosmic-text emits no run for the empty line after it,
        // so the layout loop feeds a sentinel space. The caret at the
        // real end offset must land on that new line immediately.
        let buf = shaped("hello\n ");
        let height: f32 = buf.layout_runs().map(|r| r.line_height).sum();
        assert!((height - 60.0).abs() < 0.01, "height {height}");
        let (x, y) = compute_cursor_pos(&buf, 6, false, true);
        assert!(
            x.abs() < 0.01 && (y - 30.0).abs() < 0.01,
            "caret ({x}, {y})"
        );
        assert_eq!(buffer_line_starts(&buf), vec![0, 6]);
    }
}
