//! Own text renderer on wgpu: cosmic-text shaping per line, a glyph atlas, instanced quads.

use std::{collections::HashMap, fmt::Write};

use cosmic_text::{Attrs, AttrsList, BufferLine, CacheKey, Ellipsize, Family, FontSystem, Hinting, LayoutGlyph, LineEnding, Shaping, Style, SwashCache, SwashContent, Weight, Wrap};
use prowl_core::{
    anim::Smooth,
    editor::{Editor, View},
    layout::Rect,
    motion::{line_col, line_len},
    modal::Mode,
    picture::Picture,
    terminal::{self, Terminal},
    vcs::Mark,
    theme::{CursorShape, LineNumbers, Rgb, Theme, linear},
};
use ropey::Rope;
use tree_sitter::{Node, QueryCursor, StreamingIterator};

const ATLAS: u32 = 1024;
const TAB_WIDTH: u16 = 4;
/// shortcut: the shaped-line cache is dropped whole when it grows past this; use an LRU if that shows up in profiles.
const MAX_CACHED_LINES: usize = 8192;

#[repr(C)]
#[derive(Clone, Copy)]
struct Instance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

#[derive(Clone, Copy)]
struct Glyph {
    uv: [f32; 2],
    /// Color emoji: drawn as is, not tinted with the text color.
    color: bool,
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

struct Shaped {
    glyphs: Vec<LayoutGlyph>,
    width: f32,
    len: usize,
}

impl Shaped {
    /// X of the char starting at byte `b`; inside a ligature, the ligature's start.
    fn x_at(&self, b: usize) -> f32 {
        self.glyphs.iter().find(|g| b < g.end).map_or(self.width, |g| g.x)
    }

    fn byte_at(&self, x: f32) -> usize {
        self.glyphs.iter().find(|g| x < g.x + g.w / 2.0).map_or(self.len, |g| g.start)
    }
}

struct Shaper {
    fonts: FontSystem,
    lines: HashMap<String, Shaped>,
    /// Terminal text in bold, italic, and bold italic.
    styled: [HashMap<String, Shaped>; 3],
    family: String,
    size: f32,
}

impl Shaper {
    fn get(&mut self, text: &str) -> &Shaped {
        self.get_styled(text, 0)
    }

    /// `style`: 0 regular, 1 bold, 2 italic, 3 bold italic.
    fn get_styled(&mut self, text: &str, style: usize) -> &Shaped {
        let map = match style {
            0 => &mut self.lines,
            s => &mut self.styled[s - 1],
        };
        if !map.contains_key(text) {
            if map.len() >= MAX_CACHED_LINES {
                map.clear();
            }
            let mut attrs = Attrs::new().family(Family::Name(&self.family));
            if style & 1 != 0 {
                attrs = attrs.weight(Weight::BOLD);
            }
            if style & 2 != 0 {
                attrs = attrs.style(Style::Italic);
            }
            let mut line = BufferLine::new(text, LineEnding::None, AttrsList::new(&attrs), Shaping::Advanced);
            let layout = line.layout(&mut self.fonts, self.size, None, Wrap::None, Ellipsize::None, None, TAB_WIDTH, Hinting::default());
            let shaped = Shaped {
                glyphs: layout.first().map(|l| l.glyphs.clone()).unwrap_or_default(),
                width: layout.first().map_or(0.0, |l| l.w),
                len: text.len(),
            };
            map.insert(text.to_string(), shaped);
        }
        &map[text]
    }
}

/// A closed fold's marker after its first line: the ellipsis, then the fold's last line when it
/// is a short closer (`}`, `};`, `end`, `*/`). Brackets close right after it, `{…}`; words get
/// spaces, `then … end`.
fn fold_marker(rope: &Rope, last: usize, ellipsis: &str, out: &mut String) {
    let line = rope.line(last);
    let (mut start, mut end) = (None, 0);
    for (i, c) in line.chars().take(line_len(rope, last)).enumerate() {
        if !c.is_whitespace() {
            start.get_or_insert(i);
            end = i + 1;
        }
    }
    let closer = line.slice(start.unwrap_or(end)..end);
    let short = (1..=4).contains(&closer.len_chars());
    let bracket = short && ")]}".contains(closer.char(0));
    let space = if bracket { "" } else { " " };
    out.push_str(space);
    out.push_str(ellipsis);
    if short {
        out.push_str(space);
        out.extend(closer.chunks());
    }
}

/// Line `l` without its line break, into a reused String.
fn line_text(rope: &Rope, l: usize, out: &mut String) {
    out.clear();
    for c in rope.line(l).chunks() {
        out.push_str(c);
    }
    while out.ends_with(['\n', '\r']) {
        out.pop();
    }
}

pub struct TextRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    instance_buf: wgpu::Buffer,
    atlas: wgpu::Texture,
    shelf: (u32, u32, u32),
    atlas_full: bool,
    glyphs: HashMap<CacheKey, Option<Glyph>>,
    instances: Vec<Instance>,
    /// Scissor rect, instances, and the picture they show (drawn by the image pipeline).
    draws: Vec<([u32; 4], std::ops::Range<u32>, Option<u64>)>,
    image_pipeline: wgpu::RenderPipeline,
    image_layout: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    /// Uploaded pictures by `Picture::id`: texture, bind group, size in texels.
    pictures: HashMap<u64, (wgpu::Texture, wgpu::BindGroup, [f32; 2])>,
    shaper: Shaper,
    swash: SwashCache,
    scratch: String,
    /// Visible text of a pane and the search matches in it (byte ranges in the rope), reused.
    hl_text: String,
    hl: Vec<(usize, usize)>,
    /// Syntax colors of the visible text: (start byte, end byte, color, node id), by start; the
    /// subset touching the current line; each language's capture colors (cleared by `set_theme`).
    spans: Vec<(usize, usize, Rgb, usize)>,
    /// What `spans` was computed for: view, buffer, its version, tree generation, first and last line.
    /// shortcut: one cache for all views, so split windows recompute every frame; key it per view if that shows.
    spans_for: Option<(usize, usize, u64, u64, usize, usize)>,
    line_spans: Vec<(usize, usize, Rgb)>,
    capture_colors: HashMap<String, Vec<Option<Rgb>>>,
    query_cursor: QueryCursor,
    /// The focused cursor's top left in physical pixels, for popups anchored to it.
    pub cursor: [f32; 2],
    numbers: LineNumbers,
    /// The focused view's extra cursors gliding like the main one. Placed at once when their
    /// number changes or they come into view.
    extras: Vec<Extra>,
    /// A terminal row's text, and each char's byte in it, column, color and style (as
    /// `Shaper::get_styled`); reused.
    term_text: String,
    /// The rows a view shows: screen row, line, the row's byte range in the line, whether it is
    /// the line's last row; and that line's text. Reused.
    vis_rows: Vec<(usize, usize, usize, usize, bool)>,
    line_buf: String,
    /// The color literals on the row being drawn: byte range and text color. Reused.
    swatches: Vec<(usize, usize, Rgb)>,
    term_cells: Vec<(usize, u16, Rgb, u8)>,
    /// Physical pixels.
    pub line_h: f32,
    pub cell_w: f32,
    baseline: f32,
    pad: f32,
    /// The code font's size factor (`font.bigger` and the like): font and line height only.
    pub zoom: f32,
}

fn bytes<T: Copy>(v: &[T]) -> &[u8] {
    // Safe: only used with repr(C) structs of f32 without padding.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

impl TextRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, theme: &Theme, scale: f32) -> Self {
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // RGBA for color emoji; sRGB so the shader reads linear color.
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Texel (0, 0) is opaque: solid rects sample it.
        write_atlas(queue, &atlas, 0, 0, 1, 1, &[255; 4]);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text uniforms"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas.create_view(&Default::default())),
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("text.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            })),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let image_shader = device.create_shader_module(wgpu::include_wgsl!("image.wgsl"));
        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&image_layout)], immediate_size: 0 })),
            vertex: wgpu::VertexState {
                module: &image_shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &image_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let mut r = Self {
            image_pipeline,
            image_layout,
            image_sampler,
            pictures: HashMap::new(),
            pipeline,
            bind_group,
            uniforms,
            instance_buf: instance_buffer(device, 4096),
            atlas,
            shelf: (1, 0, 1),
            atlas_full: false,
            glyphs: HashMap::new(),
            instances: Vec::with_capacity(4096),
            draws: Vec::new(),
            shaper: Shaper { fonts: FontSystem::new(), lines: HashMap::new(), styled: Default::default(), family: String::new(), size: 0.0 },
            swash: SwashCache::new(),
            scratch: String::new(),
            hl_text: String::new(),
            hl: Vec::new(),
            spans: Vec::new(),
            spans_for: None,
            line_spans: Vec::new(),
            capture_colors: HashMap::new(),
            query_cursor: QueryCursor::new(),
            cursor: [0.0; 2],
            numbers: LineNumbers::Off,
            extras: Vec::new(),
            term_text: String::new(),
            vis_rows: Vec::new(),
            line_buf: String::new(),
            swatches: Vec::new(),
            term_cells: Vec::new(),
            line_h: 0.0,
            cell_w: 0.0,
            baseline: 0.0,
            pad: 0.0,
            zoom: 1.0,
        };
        r.set_theme(theme, scale);
        r
    }

    /// Applies font and size changes from a (re)loaded theme or a new scale factor.
    pub fn set_theme(&mut self, theme: &Theme, scale: f32) {
        // Generic "monospace" shapes ~100x slower in cosmic-text (measured: ~100 ms vs ~1 ms per page), so resolve it once.
        // A family that is not installed would shape with whatever font comes first: use monospace.
        let db = self.shaper.fonts.db();
        let installed = |f: &str| db.faces().any(|face| face.families.iter().any(|(n, _)| n == f));
        self.shaper.family = match theme.font_family.as_str() {
            f if f != "monospace" && installed(f) => f.to_string(),
            _ => db.family_name(&cosmic_text::fontdb::Family::Monospace).to_string(),
        };
        self.shaper.size = theme.font_size * scale * self.zoom;
        self.shaper.lines.clear();
        self.shaper.styled.iter_mut().for_each(HashMap::clear);
        self.glyphs.clear();
        self.capture_colors.clear();
        self.spans_for = None;
        self.shelf = (1, 0, 1);
        self.line_h = (theme.line_height * scale * self.zoom).round();
        self.pad = (theme.padding * scale).round();
        self.numbers = theme.line_numbers;
        let mut probe = BufferLine::new("M", LineEnding::None, AttrsList::new(&Attrs::new().family(Family::Name(&self.shaper.family))), Shaping::Advanced);
        let l = &probe.layout(&mut self.shaper.fonts, self.shaper.size, None, Wrap::None, Ellipsize::None, None, TAB_WIDTH, Hinting::default())[0];
        self.cell_w = l.w;
        self.baseline = ((self.line_h - (l.max_ascent + l.max_descent)) / 2.0 + l.max_ascent).round();
    }

    /// The font file (bytes, face index) of a family name or a generic one (`monospace`,
    /// `sans-serif`, `serif`), from the system fonts the text view uses: the chrome draws with it.
    pub fn font_file(&self, family: &str) -> Option<(Vec<u8>, u32)> {
        self.font_file_styled(family, false, false)
    }

    /// A face of `family`: bold, italic, or the nearest the system has.
    pub fn font_file_styled(&self, family: &str, bold: bool, italic: bool) -> Option<(Vec<u8>, u32)> {
        use cosmic_text::fontdb::{Family as F, Query, Style, Weight};
        let db = self.shaper.fonts.db();
        let family = match family {
            "monospace" => F::Monospace,
            "sans-serif" => F::SansSerif,
            "serif" => F::Serif,
            f => F::Name(f),
        };
        let weight = if bold { Weight::BOLD } else { Weight::NORMAL };
        let style = if italic { Style::Italic } else { Style::Normal };
        let id = db.query(&Query { families: &[family], weight, style, ..Default::default() })?;
        db.with_face_data(id, |data, index| (data.to_vec(), index))
    }

    /// The regular face of the first installed family whose name contains `part` (case ignored),
    /// for the file icons (`ui.icon_font`, "Nerd Font" by default).
    pub fn font_file_like(&self, part: &str) -> Option<(Vec<u8>, u32)> {
        let db = self.shaper.fonts.db();
        let part = part.to_lowercase();
        let mut names: Vec<&str> = db.faces().flat_map(|f| f.families.iter().map(|(n, _)| n.as_str())).filter(|n| n.to_lowercase().contains(&part)).collect();
        names.sort_unstable();
        // Proportional "Propo" variants have narrow icons; prefer the others.
        let name = names.iter().find(|n| !n.contains("Propo")).or(names.first())?;
        self.font_file(name)
    }

    /// Char index under the physical point (x, y) in view `vi` drawn at `r`: the nearest one.
    pub fn hit(&mut self, editor: &Editor, vi: usize, r: Rect, x: f32, y: f32) -> usize {
        self.locate(editor, vi, r, x, y).0
    }

    /// The char whose glyph is under the point; None over empty space (past a line's end, below
    /// the last line, in the padding).
    pub fn hit_text(&mut self, editor: &Editor, vi: usize, r: Rect, x: f32, y: f32) -> Option<usize> {
        let (c, inside) = self.locate(editor, vi, r, x, y);
        inside.then_some(c)
    }

    /// The terminal cell under the physical point (x, y) in view `vi` drawn at `r`: its line
    /// (from the top of the screen; negative in the scrollback), column, and whether the point is
    /// on its right half.
    pub fn term_cell(&self, editor: &Editor, vi: usize, r: Rect, x: f32, y: f32) -> (i32, usize, bool) {
        let oy = (r.y + self.pad + editor.views[vi].scroll_y.value * self.line_h).round();
        let fx = ((x - r.x - self.pad) / self.cell_w).max(0.0);
        (((y - oy) / self.line_h).floor() as i32, fx as usize, fx.fract() >= 0.5)
    }

    /// Width of the line numbers before the text's padding: the digits of the last line (at
    /// least two) and a padding before them.
    /// Where a pane's text starts, from its left edge (physical pixels).
    pub fn text_x(&self, rope: &Rope) -> f32 {
        self.gutter(rope) + self.pad
    }

    fn gutter(&self, rope: &Rope) -> f32 {
        if self.numbers == LineNumbers::Off {
            return 0.0;
        }
        let digits = rope.len_lines().max(10).ilog10() + 1;
        self.pad + digits as f32 * self.cell_w
    }

    fn locate(&mut self, editor: &Editor, vi: usize, r: Rect, x: f32, y: f32) -> (usize, bool) {
        let v = &editor.views[vi];
        let rope = &editor.buffers[v.buf].rope;
        let b = &editor.buffers[v.buf];
        let rel_y = (y - r.y - self.pad) / self.line_h + v.scroll_y.value;
        let row = rel_y.floor().max(0.0) as usize;
        let last = rope.len_lines() - 1;
        let (line, seg) = b.sline_of(row);
        let below = row >= b.srow_of(last) + b.line_rows(last);
        line_text(rope, line, &mut self.scratch);
        let (a, e) = prowl_core::wrap::rows(&self.scratch, b.wrap.get()).nth(seg).unwrap_or((0, self.scratch.len()));
        let rel_x = x - r.x - self.gutter(rope) - self.pad + v.scroll_x.value;
        let shaped = self.shaper.get(&self.scratch[a..e]);
        let inside = rel_y >= 0.0 && !below && (0.0..shaped.width).contains(&rel_x);
        // Nearest char boundary for the cursor (a wrapped row's end is the next row's start: its
        // last char then); the glyph under the point for hovering.
        let byte = if inside { shaped.glyphs.iter().find(|g| rel_x < g.x + g.w).map_or(shaped.len, |g| g.start) } else { shaped.byte_at(rel_x) };
        let byte = if a + byte == e && e < self.scratch.len() { self.scratch[..e].char_indices().last().map_or(a, |(i, _)| i) } else { a + byte };
        (rope.byte_to_char(rope.line_to_byte(line) + byte), inside)
    }

    /// Draws the panes into `target` (size in physical pixels), advancing view animations by `dt`.
    /// Returns true while an animation still runs.
    #[allow(clippy::too_many_arguments)]
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [f32; 2], editor: &mut Editor, panes: &[(usize, Rect)], theme: &Theme, dt: f32) -> bool {
        if self.atlas_full {
            self.glyphs.clear();
            self.shelf = (1, 0, 1);
            self.atlas_full = false;
        }
        self.instances.clear();
        self.draws.clear();
        let (lh, pad, cw) = (self.line_h, self.pad, self.cell_w);
        let mut text = std::mem::take(&mut self.scratch);
        let mut animating = false;
        // Textures of pictures whose buffers closed go.
        self.pictures.retain(|id, _| editor.buffers.iter().any(|b| b.picture.as_ref().is_some_and(|p| p.id == *id)));
        for &(vi, r) in panes {
            let clip = [r.x.max(0.0) as u32, r.y.max(0.0) as u32, ((r.x + r.w).min(size[0]) - r.x.max(0.0)).max(0.0) as u32, ((r.y + r.h).min(size[1]) - r.y.max(0.0)).max(0.0) as u32];
            let bi = editor.views[vi].buf;
            if let Some(p) = editor.buffers[bi].picture.as_deref_mut() {
                animating |= self.draw_picture(device, queue, p, r, clip, theme, dt);
                continue;
            }
            let b = &editor.buffers[bi];
            if b.md.is_some() || b.build.is_some() || b.git.is_some() || b.debug.is_some() || b.dashboard.is_some() {
                // A Markdown preview, build, git or debug buffer, or the start page: the UI draws it over this background.
                let bg = if b.md.is_some() { theme.md_bg } else if b.build.is_some() { theme.build_bg } else if b.git.is_some() { theme.git_bg } else if b.dashboard.is_some() { theme.dash_bg } else { theme.debug_bg };
                let start = self.instances.len() as u32;
                self.instances.push(Instance { rect: [r.x, r.y, r.w, r.h], uv: [0.0; 4], color: linear(bg) });
                self.draws.push((clip, start..start + 1, None));
                continue;
            }
            let focused = vi == editor.focus;
            // The focused view of a terminal sizes it, else its first one: two would fight.
            let sizes = focused || editor.views[editor.focus].buf != bi && editor.views.iter().position(|v| v.buf == bi) == Some(vi);
            if let Some(t) = editor.buffers[bi].term.as_deref_mut() {
                animating |= self.draw_terminal(queue, t, &mut editor.views[vi], focused, sizes, r, clip, theme, dt);
                continue;
            }
            let start = self.instances.len() as u32;
            let sel = editor.sel_range(vi);
            let blocked = editor.block().filter(|_| focused);
            let shape = match editor.vim.mode {
                Mode::Insert => theme.cursor_insert,
                Mode::Replace => theme.cursor_replace,
                _ => theme.cursor_normal,
            };
            let block = focused && shape == CursorShape::Block;
            let visual = focused && editor.vim.mode.is_visual();
            let vline = editor.vim.mode == Mode::VisualLine;
            let v = &mut editor.views[vi];
            // An edited tree that is not reparsed yet still has the right offsets: the edit shows now,
            // with the edited token's old colors until the reparse after this frame.
            let b = &editor.buffers[v.buf];
            let (rope, syntax, version) = (&b.rope, &b.syntax, b.version);
            let generation = syntax.as_ref().map_or(0, |s| s.generation);
            v.rows = ((r.h - pad) / lh).floor().max(1.0) as usize;

            let (cl, _) = line_col(rope, v.sel.head);
            let gw = self.gutter(rope);
            // Long lines wrap at the cells the text area holds (option `text.wrap`).
            let cols = if editor.search.opts.text_wrap { ((r.w - gw - 2.0 * pad - cw) / cw).floor().max(1.0) as usize } else { 0 };
            b.wrap.set(cols);
            line_text(rope, cl, &mut text);
            let cursor_byte = rope.char_to_byte(v.sel.head) - rope.line_to_byte(cl);
            let (sa, se) = prowl_core::wrap::rows(&text, cols).filter(|r| r.0 <= cursor_byte).last().unwrap_or((0, text.len()));
            let cx = self.shaper.get(&text[sa..se]).x_at(cursor_byte - sa);
            v.cursor_x.target = cx;
            // Vertical positions are screen rows: a closed fold takes one, a wrapped line several.
            let cl_row = b.srow_at(v.sel.head);
            let (cl_top, cl_rows) = (b.srow_of(cl), b.line_rows(cl));
            v.cursor_y.target = cl_row as f32;
            if cols > 0 {
                v.scroll_x.target = 0.0;
                v.follow = false;
            }
            if v.follow {
                let visible = (r.w - gw - 2.0 * pad - cw).max(0.0);
                if cx < v.scroll_x.target {
                    v.scroll_x.target = (cx - 4.0 * cw).max(0.0);
                } else if cx > v.scroll_x.target + visible {
                    v.scroll_x.target = cx - visible + 4.0 * cw;
                }
                v.follow = false;
            }
            animating |= v.tick(dt, theme);

            let ox = (r.x + gw + pad - v.scroll_x.value).round();
            let oy = (r.y + pad - v.scroll_y.value * lh).round();
            let solid = |rect, c: Rgb| Instance { rect, uv: [0.0; 4], color: linear(c) };
            // A solid rect with corners of radius `r` (the shader rounds them; 0: square).
            let rounded = |rect: [f32; 4], r: f32, c: Rgb| Instance { rect, uv: [0.0, 0.0, 0.0, -r], color: linear(c) };
            let thin = (theme.cursor_width * lh / theme.line_height).max(1.0);
            self.instances.push(solid([r.x, r.y, r.w, r.h], theme.bg));
            self.instances.push(solid([r.x, oy + cl_top as f32 * lh, r.w, cl_rows as f32 * lh], theme.cursorline));

            let snap = focused && self.extras.len() != b.cursors.len();
            if snap {
                self.extras.clear();
                self.extras.resize(b.cursors.len(), Default::default());
            }
            for e in &mut self.extras {
                (e.was, e.shown) = (e.shown, false);
            }
            let first_row = v.scroll_y.value.floor() as usize;
            let (first, skip) = b.sline_of(first_row);
            let first = first.min(rope.len_lines() - 1);
            // The rows shown: each line's wrapped rows, from the first row on.
            let mut vis = std::mem::take(&mut self.vis_rows);
            vis.clear();
            'rows: for l in b.shown_lines(first) {
                line_text(rope, l, &mut self.line_buf);
                let n = prowl_core::wrap::rows(&self.line_buf, cols).count();
                for (k, (a, e)) in prowl_core::wrap::rows(&self.line_buf, if b.closed_at(l).is_some() { 0 } else { cols }).enumerate().skip(if l == first { skip } else { 0 }) {
                    if vis.len() >= v.rows + 2 {
                        break 'rows;
                    }
                    vis.push((first_row + vis.len(), l, a, e, k + 1 == n || b.closed_at(l).is_some()));
                }
            }
            // The debugger: this file's breakpoints, and the line the shown frame is at.
            let breakpoints = b.path.as_ref().and_then(|p| editor.debug.breakpoints.get(p)).map_or(&[][..], Vec::as_slice);
            // Git: lines changed since the index, and the cursor line's blame.
            let git_marks = b.vcs.as_ref().map_or(&[][..], |g| g.marks.as_slice());
            let blame = b.vcs.as_ref().filter(|_| editor.blame && vi == editor.focus).and_then(|g| g.blame.get(cl));
            let stopped = editor.debug.at.as_ref().filter(|(p, _)| b.path.as_ref() == Some(p)).map(|a| a.1);
            // Line range of what is shown (hidden lines inside it are searched too, not drawn).
            let last = b.shown_lines(first).take(v.rows + 2).last().map_or(first, |l| l + 1);
            self.hl.clear();
            if let Some(re) = editor.search.highlighted() {
                // Only the visible lines are searched: a match reaching outside them is not drawn.
                let base = rope.line_to_byte(first);
                self.hl_text.clear();
                self.hl_text.extend(rope.byte_slice(base..rope.line_to_byte(last)).chunks());
                self.hl.extend(re.find_iter(&self.hl_text).filter(|m| !m.is_empty()).map(|m| (base + m.start(), base + m.end())));
            }
            let head_b = rope.char_to_byte(v.sel.head);
            let current = editor.search.leads_to(vi).map_or(head_b, |c| rope.char_to_byte(c.min(rope.len_chars())));
            // The Ctrl link, as bytes.
            let link = editor.lsp.link.filter(|l| l.0 == v.buf).map(|(_, s, e)| (rope.char_to_byte(s.min(rope.len_chars())), rope.char_to_byte(e.min(rope.len_chars()))));
            let key = Some((vi, v.buf, version, generation, first, last));
            if self.spans_for != key {
                self.spans_for = key;
                self.spans.clear();
            }
            // Each layer's captures (Markdown: blocks, then the inline text), inner spans winning.
            let fresh = self.spans.is_empty();
            for (lang, tree) in syntax.iter().filter(|_| fresh).flat_map(|s| s.layers()) {
                let q = &lang.highlights;
                if !self.capture_colors.contains_key(&lang.name) {
                    self.capture_colors.insert(lang.name.clone(), q.capture_names().iter().map(|n| theme.syntax_color(n)).collect());
                }
                let colors = &self.capture_colors[&lang.name];
                self.query_cursor.set_byte_range(rope.line_to_byte(first)..rope.line_to_byte(last));
                let text = |n: Node| rope.byte_slice(n.byte_range()).chunks().map(str::as_bytes);
                let mut caps = self.query_cursor.captures(q, tree.root_node(), text);
                while let Some((m, i)) = caps.next() {
                    let c = m.captures()[*i];
                    let Some(color) = colors[c.index as usize] else { continue };
                    let (r, id) = (c.node.byte_range(), c.node.id());
                    // The last pattern that captures a node wins (as in tree-sitter's own highlighter).
                    match self.spans.iter_mut().rev().take_while(|s| s.0 == r.start).find(|s| s.3 == id) {
                        Some(s) => s.2 = color,
                        None => self.spans.push((r.start, r.end, color, id)),
                    }
                    // TODO, FIX, NOTE, WARN, HACK, PERF in a comment: their own colors, inside its span.
                    if q.capture_names()[c.index as usize].starts_with("comment") {
                        self.hl_text.clear(); // the search above is done with it
                        self.hl_text.extend(rope.byte_slice(r.clone()).chunks());
                        for (off, len, role) in prowl_core::syntax::comment_tags(&self.hl_text) {
                            if let Some(color) = theme.syntax_color(role) {
                                self.spans.push((r.start + off, r.start + off + len, color, usize::MAX));
                            }
                        }
                    }
                }
            }
            for pass in 0..2 {
                // Pass 0: selection rects, then the cursor; pass 1: glyphs on top.
                for &(row, l, a, e, last_row) in &vis {
                    // This row's part of the line (all of it unless it wraps).
                    line_text(rope, l, &mut self.line_buf);
                    text.clear();
                    text.push_str(&self.line_buf[a..e]);
                    let content = text.len();
                    if let Some((_, end)) = b.closed_at(l) {
                        fold_marker(rope, end, &theme.fold_ellipsis, &mut text);
                    }
                    self.shaper.get(&text);
                    let shaped = &self.shaper.lines[text.as_str()]; // field borrow, so rasterize can use the fonts
                    let y = oy + (row as f32 + v.slid(l)) * lh;
                    let lb = rope.line_to_byte(l) + a;
                    let (ls, le) = (rope.byte_to_char(lb), rope.byte_to_char(lb + content));
                    let line_start = rope.line_to_char(l);
                    // A char at the end of a wrapped row is the next row's first.
                    let on_row = |c: usize| (ls..le).contains(&c) || last_row && c == le;
                    // Color literals (`#rrggbb`, `rgba(…)`) on their own color, text in the theme color that reads on it.
                    self.swatches.clear();
                    if editor.search.opts.text_colors {
                        for (range, c) in prowl_core::color::literals(&text[..content]) {
                            let (bg, fg) = swatch(c, theme);
                            if pass == 0 {
                                let (xa, xb) = (shaped.x_at(range.start), shaped.x_at(range.end));
                                self.instances.push(rounded([ox + xa, y + thin, xb - xa, lh - 2.0 * thin], theme.cursor_radius * lh / theme.line_height, bg));
                            }
                            self.swatches.push((range.start, range.end, fg));
                        }
                    }
                    let swatches = &self.swatches;
                    if pass == 0 {
                        if stopped == Some(l) {
                            self.instances.push(rounded([r.x + pad / 2.0, y, r.w - pad, lh], theme.row_radius * lh / theme.line_height, theme.debug_line));
                        }
                        if b.closed_at(l).is_some() {
                            self.instances.push(solid([r.x, y, r.w, lh], theme.fold));
                        }
                        let leb = rope.char_to_byte(le);
                        for &(s, e) in self.hl.iter().filter(|(s, e)| *s <= leb && *e > lb) {
                            let xa = shaped.x_at(s.max(lb) - lb);
                            let xb = shaped.x_at(e.min(leb) - lb);
                            let nl = if e > leb { cw } else { 0.0 };
                            self.instances.push(solid([ox + xa, y, xb - xa + nl, lh], if s == current { theme.search_current } else { theme.search_match }));
                        }
                        let sel = blocked.map_or(sel.clone(), |b| b.row(rope, l));
                        if sel.start <= le && sel.end > ls && !sel.is_empty() {
                            let b = |c: usize| rope.char_to_byte(c) - lb;
                            let xa = shaped.x_at(b(sel.start.max(ls)));
                            let xb = shaped.x_at(b(sel.end.min(le)));
                            let nl = if sel.end > le { cw } else { 0.0 };
                            self.instances.push(solid([ox + xa, y, xb - xa + nl, lh], theme.selection));
                        }
                        // Multiple cursors: each one's Visual selection, then the cursor.
                        for (ci, c) in b.cursors.iter().map(|c| &c.sel).enumerate() {
                            let mut r = c.range();
                            if visual {
                                r.end = (r.end + 1).min(rope.len_chars());
                                if vline {
                                    r = rope.line_to_char(rope.char_to_line(r.start))..rope.line_to_char((rope.char_to_line(r.end.saturating_sub(1)) + 1).min(rope.len_lines()));
                                }
                            }
                            let x = |c: usize| shaped.x_at(rope.char_to_byte(c) - lb);
                            if visual && r.start <= le && r.end > ls {
                                let (xa, xb) = (x(r.start.max(ls)), x(r.end.min(le)));
                                let nl = if r.end > le { cw } else { 0.0 };
                                self.instances.push(solid([ox + xa, y, xb - xa + nl, lh], theme.selection));
                            }
                            if on_row(c.head) {
                                if focused {
                                    // Drawn with the main cursor, from where they glide.
                                    let e = &mut self.extras[ci];
                                    (e.x.target, e.row.target, e.shown) = (x(c.head), row as f32, true);
                                } else {
                                    let radius = if shape == CursorShape::Block { theme.cursor_radius * lh / theme.line_height } else { 0.0 };
                                    self.instances.push(rounded(cursor_rect(shape, ox + x(c.head), y, cw, lh, thin), radius, theme.cursor_extra));
                                }
                            }
                        }
                        // shortcut: every diagnostic is checked on every visible line; index by line if a file has thousands.
                        for d in b.diagnostics.iter().filter(|d| d.start <= le && d.end >= ls) {
                            let b = |c: usize| rope.char_to_byte(c.clamp(ls, le)) - lb;
                            let xa = shaped.x_at(b(d.start));
                            let xb = shaped.x_at(b(d.end)).max(xa + cw);
                            self.instances.push(solid([ox + xa, y + lh - thin, xb - xa, thin], theme.diagnostic[d.severity as usize - 1]));
                        }
                        for &(s, e) in b.snippet.iter().flat_map(|s| s.left()).filter(|(s, e)| s < e && *s <= le && *e >= ls) {
                            let b = |c: usize| rope.char_to_byte(c.clamp(ls, le)) - lb;
                            let (xa, xb) = (shaped.x_at(b(s)), shaped.x_at(b(e)));
                            self.instances.push(solid([ox + xa, y + lh - thin, xb - xa, thin], theme.snippet));
                        }
                        if let Some((a, e)) = link.filter(|(a, e)| *a < leb && *e > lb) {
                            let (xa, xb) = (shaped.x_at(a.max(lb) - lb), shaped.x_at(e.min(leb) - lb));
                            self.instances.push(solid([ox + xa, y + lh - thin, xb - xa, thin], theme.link));
                        }
                        continue;
                    }
                    let lend = lb + content;
                    self.line_spans.clear();
                    self.line_spans.extend(self.spans.iter().filter(|s| s.0 < lend && s.1 > lb).map(|s| (s.0, s.1, s.2)));
                    let line_spans = &self.line_spans;
                    let mut atlas = Atlas { swash: &mut self.swash, fonts: &mut self.shaper.fonts, queue, texture: &self.atlas, shelf: &mut self.shelf, full: &mut self.atlas_full, glyphs: &mut self.glyphs };
                    atlas.push(&shaped.glyphs, (ox, y + self.baseline), &mut self.instances, |g| {
                        // The innermost span (latest start, then earliest end) colors the glyph.
                        let at = lb + g.start;
                        // shortcut: each glyph checks every extra cursor; index them by line if hundreds show up.
                        if block && (at == head_b || b.cursors.iter().any(|c| rope.char_to_byte(c.sel.head) == at)) {
                            theme.cursor_text
                        } else if link.is_some_and(|(a, e)| a <= at && at < e) {
                            theme.link
                        } else if let Some(s) = swatches.iter().find(|s| s.0 <= g.start && g.start < s.1) {
                            s.2
                        } else if g.start >= content {
                            theme.fold_text
                        } else {
                            line_spans.iter().filter(|s| s.0 <= at && at < s.1).max_by_key(|s| (s.0, std::cmp::Reverse(s.1))).map_or(theme.text, |s| s.2)
                        }
                    });
                    // The most severe diagnostic starting on the line, as text after it (its last row);
                    // else the blame.
                    if !last_row {
                        continue;
                    }
                    let diagnostic = b.diagnostics.iter().filter(|d| (line_start..=le).contains(&d.start)).min_by_key(|d| d.severity);
                    let line_w = shaped.width;
                    if let Some(msg) = blame.filter(|_| diagnostic.is_none() && l == cl) {
                        let x = ox + line_w + pad * 3.0;
                        self.shaper.get(msg);
                        let shaped = &self.shaper.lines[msg.as_str()];
                        let mut atlas = Atlas { swash: &mut self.swash, fonts: &mut self.shaper.fonts, queue, texture: &self.atlas, shelf: &mut self.shelf, full: &mut self.atlas_full, glyphs: &mut self.glyphs };
                        atlas.push(&shaped.glyphs, (x, y + self.baseline), &mut self.instances, |_| theme.git_blame);
                    }
                    if let Some(d) = diagnostic {
                        let msg = d.message.lines().next().unwrap_or_default();
                        let x = ox + line_w + pad * 1.5;
                        let shaped = self.shaper.get(msg);
                        let width = shaped.width;
                        let shaped = &self.shaper.lines[msg];
                        let fg = theme.diagnostic[d.severity as usize - 1];
                        let bg = theme.diagnostic_bg[d.severity as usize - 1];
                        self.instances.push(solid([x - pad / 2.0, y + thin, width + pad, lh - 2.0 * thin], bg));
                        let mut atlas = Atlas { swash: &mut self.swash, fonts: &mut self.shaper.fonts, queue, texture: &self.atlas, shelf: &mut self.shelf, full: &mut self.atlas_full, glyphs: &mut self.glyphs };
                        atlas.push(&shaped.glyphs, (x, y + self.baseline), &mut self.instances, |_| fg);
                    }
                }
                if pass == 0 && focused {
                    for e in self.extras.iter_mut().filter(|e| e.shown) {
                        if snap || !e.was {
                            (e.x.value, e.row.value) = (e.x.target, e.row.target);
                        }
                        animating |= e.x.step(dt, theme.cursor_anim_ms) | e.row.step(dt, theme.cursor_anim_ms);
                        let radius = if shape == CursorShape::Block { theme.cursor_radius * lh / theme.line_height } else { 0.0 };
                        self.instances.push(rounded(cursor_rect(shape, ox + e.x.value, oy + e.row.value * lh, cw, lh, thin), radius, theme.cursor_extra));
                    }
                    let (x, y) = (ox + v.cursor_x.value, oy + v.cursor_y.value * lh);
                    self.cursor = [x, y];
                    let rect = match (focused, shape) {
                        (true, CursorShape::Block) => [x, y, cw, lh],
                        (true, CursorShape::Underline) => [x, y + lh - thin, cw, thin],
                        _ => [x, y, thin, lh],
                    };
                    let radius = if focused && shape == CursorShape::Block { theme.cursor_radius * lh / theme.line_height } else { 0.0 };
                    self.instances.push(rounded(rect, radius, theme.cursor));
                }
            }
            if self.numbers != LineNumbers::Off {
                // Over the text, so a line scrolled sideways slides under the numbers.
                let cy = oy + cl_top as f32 * lh;
                self.instances.push(solid([r.x, r.y, gw + pad, r.h], theme.bg));
                self.instances.push(solid([r.x, cy, gw + pad, cl_rows as f32 * lh], theme.cursorline));
                let cl_line_row = b.row_of(cl);
                for &(row, l, a, _, _) in &vis {
                    let current = l == cl;
                    // Distances count lines (as `j`/`k` move), not wrapped rows; a wrapped row has no number.
                    let n = if current || self.numbers == LineNumbers::Absolute { l + 1 } else { b.row_of(l).abs_diff(cl_line_row) };
                    text.clear();
                    if a == 0 {
                        let _ = write!(text, "{n}");
                    }
                    let width = self.shaper.get(&text).width;
                    let shaped = &self.shaper.lines[text.as_str()];
                    let y = oy + row as f32 * lh;
                    let breakpoint = breakpoints.iter().find(|bp| bp.line == l);
                    let color = if stopped == Some(l) {
                        self.instances.push(rounded([r.x + pad / 2.0, y, gw + pad / 2.0, lh], theme.row_radius * lh / theme.line_height, theme.debug_line));
                        self.instances.push(solid([r.x + gw, y, pad, lh], theme.debug_line)); // square where the text goes on
                        theme.debug_accent
                    } else if current {
                        theme.gutter_number_current
                    } else {
                        theme.gutter_number
                    };
                    let mut atlas = Atlas { swash: &mut self.swash, fonts: &mut self.shaper.fonts, queue, texture: &self.atlas, shelf: &mut self.shelf, full: &mut self.atlas_full, glyphs: &mut self.glyphs };
                    atlas.push(&shaped.glyphs, (r.x + gw - width, y + self.baseline), &mut self.instances, |_| color);
                    // A git mark: a bar centered between the number and the text, a gap on both sides
                    // (a removal: a short one across the line's foot), rounded when the theme is.
                    if let Some(&(_, m)) = git_marks.iter().find(|g| g.0 == l) {
                        let bar = (pad / 4.0).max(2.0 * thin).round();
                        let x = (r.x + gw + (pad - bar) / 2.0).round();
                        let rect = if m == Mark::Delete { [x, y + lh - lh / 6.0, bar, lh / 3.0] } else { [x, y + thin, bar, lh - 2.0 * thin] };
                        let radius = if theme.rounded { bar / 2.0 } else { 0.0 };
                        self.instances.push(rounded(rect, radius, theme.gutter_diff[m as usize]));
                    }
                    // A breakpoint: its mark in the padding before the number.
                    // shortcut: with line numbers off there is no gutter and no breakpoint or git mark; give them a column of their own if that setting gets used.
                    if let Some(bp) = breakpoint.filter(|_| a == 0) {
                        let mark = theme.breakpoint.as_str();
                        self.shaper.get(mark);
                        // Smaller than the text, so it clears both the pane's edge and the digits.
                        let small: Vec<_> = self.shaper.lines[mark].glyphs.iter().map(|g| LayoutGlyph { font_size: g.font_size * 0.7, ..g.clone() }).collect();
                        let color = if bp.condition.is_some() { theme.debug_condition } else { theme.debug_breakpoint };
                        let mut atlas = Atlas { swash: &mut self.swash, fonts: &mut self.shaper.fonts, queue, texture: &self.atlas, shelf: &mut self.shelf, full: &mut self.atlas_full, glyphs: &mut self.glyphs };
                        let first = self.instances.len();
                        atlas.push(&small, (r.x, y + self.baseline), &mut self.instances, |_| color);
                        // Its ink in the middle of the padding and of the line.
                        for i in &mut self.instances[first..] {
                            i.rect[0] = (r.x + (pad - i.rect[2]) / 2.0).round();
                            i.rect[1] = (y + (lh - i.rect[3]) / 2.0).round();
                        }
                    }
                }
            }
            self.vis_rows = vis;
            self.draws.push((clip, start..self.instances.len() as u32, None));
        }
        self.scratch = text;

        if self.instance_buf.size() < std::mem::size_of_val(self.instances.as_slice()) as u64 {
            self.instance_buf = instance_buffer(device, self.instances.len().next_power_of_two());
        }
        queue.write_buffer(&self.instance_buf, 0, bytes(&self.instances));
        queue.write_buffer(&self.uniforms, 0, bytes(&[size[0], size[1], 0.0, 0.0]));

        let mut encoder = device.create_command_encoder(&Default::default());
        {
            // Shows in the gaps between panes: the UI draws a line there.
            let bg = linear(theme.bg);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("text view"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_vertex_buffer(0, self.instance_buf.slice(..));
            for (clip, range, picture) in &self.draws {
                let picture = picture.and_then(|id| self.pictures.get(&id));
                if clip[2] == 0 || clip[3] == 0 || picture.is_none() && range.is_empty() {
                    continue;
                }
                match picture {
                    Some((_, group, _)) => {
                        pass.set_pipeline(&self.image_pipeline);
                        pass.set_bind_group(0, group, &[]);
                    }
                    None => {
                        pass.set_pipeline(&self.pipeline);
                        pass.set_bind_group(0, &self.bind_group, &[]);
                    }
                }
                pass.set_scissor_rect(clip[0], clip[1], clip[2], clip[3]);
                pass.draw(0..4, range.clone());
            }
        }
        queue.submit([encoder.finish()]);
        animating
    }
}

/// An extra cursor's x (pixels from the text's start) and screen row, and whether it is on
/// screen in this frame and was in the last one.
#[derive(Clone, Copy, Default)]
struct Extra {
    x: Smooth,
    row: Smooth,
    shown: bool,
    was: bool,
}

impl TextRenderer {
    /// An image pane: its background, then the picture (uploaded on its first frame) at its zoom
    /// and center, easing toward them. True while it moves.
    #[allow(clippy::too_many_arguments)]
    fn draw_picture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, p: &mut Picture, r: Rect, clip: [u32; 4], theme: &Theme, dt: f32) -> bool {
        let start = self.instances.len() as u32;
        self.instances.push(Instance { rect: [r.x, r.y, r.w, r.h], uv: [0.0; 4], color: linear(theme.image_bg) });
        self.draws.push((clip, start..start + 1, None));
        if !p.levels.is_empty() {
            let levels = std::mem::take(&mut p.levels);
            let (w, h) = levels[0].dimensions();
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("picture"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: levels.len() as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            for (i, l) in levels.iter().enumerate() {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: i as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                    l.as_raw(),
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(l.width() * 4), rows_per_image: None },
                    wgpu::Extent3d { width: l.width(), height: l.height(), depth_or_array_layers: 1 },
                );
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("picture"),
                layout: &self.image_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.uniforms.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.image_sampler) },
                ],
            });
            self.pictures.insert(p.id, (texture, group, [w as f32, h as f32]));
        }
        let Some(&(_, _, [w, h])) = self.pictures.get(&p.id) else { return false };
        if p.fit {
            // The whole picture with a padding around it, never past the file's own size.
            let fit = ((r.w - 2.0 * self.pad) / w).min((r.h - 2.0 * self.pad) / h).min(1.0 / p.levels_scale()).max(0.01);
            (p.zoom.target, p.center[0].target, p.center[1].target) = (fit, w / 2.0, h / 2.0);
        }
        if p.zoom.value == 0.0 {
            (p.zoom.value, p.center[0].value, p.center[1].value) = (p.zoom.target, p.center[0].target, p.center[1].target);
        }
        let ms = theme.scroll_anim_ms;
        let moving = p.zoom.step(dt, ms) | p.center[0].step(dt, ms) | p.center[1].step(dt, ms);
        let s = p.zoom.value;
        let (x, y) = (r.x + r.w / 2.0 - p.center[0].value * s, r.y + r.h / 2.0 - p.center[1].value * s);
        let i = self.instances.len() as u32;
        self.instances.push(Instance { rect: [x.round(), y.round(), w * s, h * s], uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4] });
        self.draws.push((clip, i..i + 1, Some(p.id)));
        moving
    }
}

impl TextRenderer {
    /// A terminal pane: the grid fitted to the pane and drawn at the view's scroll into the
    /// scrollback, which glides to the terminal's, as the cursor does. True while either moves.
    #[allow(clippy::too_many_arguments)]
    fn draw_terminal(&mut self, queue: &wgpu::Queue, t: &mut Terminal, v: &mut View, focused: bool, sizes: bool, r: Rect, clip: [u32; 4], theme: &Theme, dt: f32) -> bool {
        use terminal::alacritty::{
            grid::Dimensions,
            index::{Column, Line, Point},
            term::cell::{Cell, Flags},
            vte::ansi::{Color, CursorShape as Shape},
        };
        let (lh, cw, pad) = (self.line_h, self.cell_w, self.pad);
        let cols = ((r.w - 2.0 * pad) / cw).floor().max(2.0) as u16;
        let rows = ((r.h - 2.0 * pad) / lh).floor().max(1.0) as u16;
        if sizes {
            t.resize(cols, rows, [cw.round() as u16, lh as u16]);
            t.set_palette(theme.terminal, theme.terminal_fg, theme.terminal_bg, theme.terminal_cursor);
        }
        v.rows = rows as usize;
        let term = t.term.lock();
        let content = term.renderable_content();
        let (cursor, colors, selection) = (content.cursor, content.colors, content.selection);
        let grid = term.grid();
        v.scroll_y.target = grid.display_offset() as f32;
        v.cursor_x.target = cursor.point.column.0 as f32 * cw;
        v.cursor_y.target = cursor.point.line.0 as f32;
        let animating = v.tick(dt, theme);

        let start = self.instances.len() as u32;
        let solid = |rect, c: Rgb| Instance { rect, uv: [0.0; 4], color: linear(c) };
        let thin = (theme.cursor_width * lh / theme.line_height).max(1.0);
        // Bold text in one of the 8 plain colors shows in its bright one, as in xterm.
        let memo = std::cell::Cell::new(None);
        let cell_colors = |cell: &Cell| {
            let fg = match cell.fg {
                Color::Named(n) if cell.flags.contains(Flags::BOLD) && (n as usize) < 8 => Color::Indexed(n as u8 + 8),
                Color::Indexed(n) if cell.flags.contains(Flags::BOLD) && n < 8 => Color::Indexed(n + 8),
                c => c,
            };
            let color = |c| terminal::color(c, colors, &theme.terminal, theme.terminal_fg, theme.terminal_bg);
            let (mut fg, mut bg) = (color(fg), color(cell.bg));
            if cell.flags.contains(Flags::INVERSE) {
                (fg, bg) = (bg, fg);
            }
            if cell.flags.contains(Flags::DIM) {
                fg = terminal::dim(fg, bg);
            }
            // Runs of cells share colors: the contrast check runs once per change.
            match memo.get() {
                Some((f, b, shown)) if (f, b) == (fg, bg) => (shown, bg),
                _ => {
                    let shown = terminal::readable(fg, bg, theme.terminal_fg, theme.terminal_bg, theme.terminal_min_contrast);
                    memo.set(Some((fg, bg, shown)));
                    (shown, bg)
                }
            }
        };
        self.instances.push(solid([r.x, r.y, r.w, r.h], theme.terminal_bg));
        let ox = r.x + pad;
        // A pane smaller than the grid (another pane sizes it) shows its bottom, where the prompt is.
        let below = grid.screen_lines().saturating_sub(rows as usize) as f32;
        let oy = (r.y + pad + (v.scroll_y.value - below) * lh).round();
        // Lines on screen, from the scrollback (negative) to the last screen line.
        let top = (((r.y + pad - oy) / lh).floor() as i32).max(-(grid.history_size() as i32));
        let bottom = (((r.y + r.h - oy) / lh).ceil() as i32).min(grid.screen_lines() as i32 - 1);
        for l in top..=bottom {
            let y = oy + l as f32 * lh;
            for (c, cell) in grid[Line(l)].into_iter().take(grid.columns()).enumerate() {
                let (fg, mut bg) = cell_colors(cell);
                if selection.is_some_and(|s| s.contains(Point::new(Line(l), Column(c)))) {
                    bg = theme.selection;
                }
                let x = ox + c as f32 * cw;
                if bg != theme.terminal_bg {
                    // A run of cells of one color is one rect.
                    match self.instances.last_mut() {
                        Some(i) if i.color == linear(bg) && i.rect[1] == y && (i.rect[0] + i.rect[2] - x).abs() < 0.5 => i.rect[2] += cw,
                        _ => self.instances.push(solid([x, y, cw, lh], bg)),
                    }
                }
                if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                    self.instances.push(solid([x, y + lh - thin, cw, thin], fg));
                }
                if cell.flags.contains(Flags::STRIKEOUT) {
                    self.instances.push(solid([x, y + (lh - thin) / 2.0, cw, thin], fg));
                }
            }
        }
        let (cx, cy) = (ox + v.cursor_x.value, oy + v.cursor_y.value * lh);
        if focused {
            self.cursor = [cx, cy];
        }
        let c = theme.terminal_cursor;
        match (focused, cursor.shape) {
            (_, Shape::Hidden) => {}
            (true, Shape::Block) => self.instances.push(solid([cx, cy, cw, lh], c)),
            (true, Shape::Underline) => self.instances.push(solid([cx, cy + lh - thin, cw, thin], c)),
            (true, Shape::Beam) => self.instances.push(solid([cx, cy, thin, lh], c)),
            // Without focus (or asked for): a hollow box.
            _ => {
                for rect in [[cx, cy, cw, thin], [cx, cy + lh - thin, cw, thin], [cx, cy, thin, lh], [cx + cw - thin, cy, thin, lh]] {
                    self.instances.push(solid(rect, c));
                }
            }
        }
        let block = focused && cursor.shape == Shape::Block;
        let (mut text, mut cells) = (std::mem::take(&mut self.term_text), std::mem::take(&mut self.term_cells));
        for l in top..=bottom {
            text.clear();
            cells.clear();
            for (c, cell) in grid[Line(l)].into_iter().take(grid.columns()).enumerate() {
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let on_cursor = block && l == cursor.point.line.0 && c == cursor.point.column.0;
                let fg = if on_cursor { theme.cursor_text } else { cell_colors(cell).0 };
                let style = cell.flags.contains(Flags::BOLD) as u8 | (cell.flags.contains(Flags::ITALIC) as u8) << 1;
                cells.push((text.len(), c as u16, fg, style));
                text.push(if cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c });
            }
            // Trailing blanks shape to nothing; without them more rows share a cached shaping.
            let len = text.trim_end_matches(' ').len();
            // Shaped in runs of one style (bold, italic), each glyph at its cell, whatever width
            // the font gave it (fallback fonts, wide chars).
            let mut i = 0;
            while i < cells.len() && cells[i].0 < len {
                let style = cells[i].3;
                let n = cells[i..].iter().take_while(|e| e.3 == style && e.0 < len).count();
                let (a, b) = (cells[i].0, cells.get(i + n).map_or(len, |e| e.0.min(len)));
                let run = &cells[i..i + n];
                i += n;
                if text[a..b].trim().is_empty() {
                    continue;
                }
                self.shaper.get_styled(&text[a..b], style as usize);
                let shaped = if style == 0 { &self.shaper.lines[&text[a..b]] } else { &self.shaper.styled[style as usize - 1][&text[a..b]] };
                let mut atlas = Atlas { swash: &mut self.swash, fonts: &mut self.shaper.fonts, queue, texture: &self.atlas, shelf: &mut self.shelf, full: &mut self.atlas_full, glyphs: &mut self.glyphs };
                atlas.push_with(&shaped.glyphs, oy + l as f32 * lh + self.baseline, &mut self.instances, |g| {
                    let (_, c, fg, _) = run[run.partition_point(|e| e.0 <= a + g.start).saturating_sub(1)];
                    (ox + c as f32 * cw - g.x, fg)
                });
            }
        }
        (self.term_text, self.term_cells) = (text, cells);
        self.draws.push((clip, start..self.instances.len() as u32, None));
        animating
    }
}

/// A cursor of `shape` with its top left at (x, y).
/// A color literal's background (its color over the editor's, by its alpha) and the theme color
/// its text reads best in: `bg` or `text`, whichever differs more in luminance.
fn swatch(c: [f32; 4], theme: &Theme) -> (Rgb, Rgb) {
    let [br, bgr, bb] = prowl_core::theme::rgb_bytes(theme.bg).map(|b| b as f32 / 255.0);
    let a = c[3];
    let mix = [c[0] * a + br * (1.0 - a), c[1] * a + bgr * (1.0 - a), c[2] * a + bb * (1.0 - a)];
    let bg = mix.iter().fold(0, |acc, v| acc << 8 | (v.clamp(0.0, 1.0) * 255.0).round() as u32);
    let luma = |c: Rgb| {
        let [r, g, b] = prowl_core::theme::rgb_bytes(c).map(|b| b as f32 / 255.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let l = luma(bg);
    let fg = if (luma(theme.bg) - l).abs() > (luma(theme.text) - l).abs() { theme.bg } else { theme.text };
    (bg, fg)
}

fn cursor_rect(shape: CursorShape, x: f32, y: f32, cw: f32, lh: f32, thin: f32) -> [f32; 4] {
    match shape {
        CursorShape::Block => [x, y, cw, lh],
        CursorShape::Underline => [x, y + lh - thin, cw, thin],
        CursorShape::Bar => [x, y, thin, lh],
    }
}

fn instance_buffer(device: &wgpu::Device, n: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("text instances"),
        size: (n * std::mem::size_of::<Instance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn write_atlas(queue: &wgpu::Queue, atlas: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: atlas, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

/// The glyph atlas and what fills it, borrowed field by field so shaped lines can stay borrowed.
struct Atlas<'a> {
    swash: &'a mut SwashCache,
    fonts: &'a mut FontSystem,
    queue: &'a wgpu::Queue,
    texture: &'a wgpu::Texture,
    shelf: &'a mut (u32, u32, u32),
    full: &'a mut bool,
    glyphs: &'a mut HashMap<CacheKey, Option<Glyph>>,
}

impl Atlas<'_> {
    /// Glyph quads of a shaped line at `origin` (x, baseline), colored by `color`.
    fn push(&mut self, glyphs: &[LayoutGlyph], origin: (f32, f32), out: &mut Vec<Instance>, color: impl Fn(&LayoutGlyph) -> Rgb) {
        self.push_with(glyphs, origin.1, out, |g| (origin.0, color(g)));
    }

    /// Like `push`, with each glyph's line origin x and color from `place` (a terminal puts
    /// every glyph at its cell).
    fn push_with(&mut self, glyphs: &[LayoutGlyph], baseline: f32, out: &mut Vec<Instance>, place: impl Fn(&LayoutGlyph) -> (f32, Rgb)) {
        for g in glyphs {
            let (x, c) = place(g);
            let p = g.physical((x, baseline), 1.0);
            let glyph = match self.glyphs.get(&p.cache_key) {
                Some(g) => *g,
                None => {
                    let g = rasterize(self.swash, self.fonts, self.queue, self.texture, self.shelf, self.full, p.cache_key);
                    if !*self.full {
                        self.glyphs.insert(p.cache_key, g);
                    }
                    g
                }
            };
            if let Some(gl) = glyph {
                out.push(Instance {
                    rect: [p.x as f32 + gl.left, p.y as f32 - gl.top, gl.w, gl.h],
                    uv: [gl.uv[0], gl.uv[1], gl.w, gl.h],
                    color: if gl.color { [1.0; 4] } else { linear(c) },
                });
            }
        }
    }
}

/// Rasterizes into the atlas with a shelf packer (`shelf` = x, y, row height). When full, sets
/// `full` so the next frame starts a fresh atlas.
fn rasterize(swash: &mut SwashCache, fonts: &mut FontSystem, queue: &wgpu::Queue, atlas: &wgpu::Texture, shelf: &mut (u32, u32, u32), full: &mut bool, key: CacheKey) -> Option<Glyph> {
    let img = swash.get_image_uncached(fonts, key)?;
    let (w, h) = (img.placement.width, img.placement.height);
    let color = match img.content {
        SwashContent::Mask => false,
        SwashContent::Color => true,
        SwashContent::SubpixelMask => return None,
    };
    if w == 0 || h == 0 {
        return None;
    }
    if shelf.0 + w > ATLAS {
        *shelf = (0, shelf.1 + shelf.2, 0);
    }
    if shelf.1 + h > ATLAS {
        *full = true;
        return None;
    }
    let (x, y) = (shelf.0, shelf.1);
    if color {
        write_atlas(queue, atlas, x, y, w, h, &img.data);
    } else {
        // Coverage as white with alpha, so masks and emoji share one RGBA atlas.
        let rgba: Vec<u8> = img.data.iter().flat_map(|a| [255, 255, 255, *a]).collect();
        write_atlas(queue, atlas, x, y, w, h, &rgba);
    }
    *shelf = (x + w + 1, y, shelf.2.max(h + 1));
    Some(Glyph { uv: [x as f32, y as f32], color, left: img.placement.left as f32, top: img.placement.top as f32, w: w as f32, h: h as f32 })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_markers() {
        let rope = Rope::from_str("fn f() {\n    x\n}\nif a then\n  end\n/* c\n */\nuse a;\nuse long::path;\n");
        let marker = |last| {
            let mut s = String::from("first");
            fold_marker(&rope, last, "…", &mut s);
            s
        };
        assert_eq!(marker(2), "first…}");
        assert_eq!(marker(4), "first … end");
        assert_eq!(marker(6), "first … */");
        assert_eq!(marker(8), "first …", "a long last line is left out");
    }
}
