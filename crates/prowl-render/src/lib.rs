//! Own text renderer on wgpu: cosmic-text shaping, a glyph atlas, instanced quads.

use std::collections::HashMap;

use cosmic_text::{Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent};
use prowl_core::{spike::SpikeView, theme::{Theme, linear}};

const ATLAS: u32 = 1024;

#[repr(C)]
#[derive(Clone, Copy)]
struct Instance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

/// Atlas position and placement of a rasterized glyph.
#[derive(Clone, Copy)]
struct Glyph {
    uv: [f32; 2],
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

pub struct TextRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    instance_buf: wgpu::Buffer,
    atlas: wgpu::Texture,
    shelf: (u32, u32, u32),
    glyphs: HashMap<CacheKey, Option<Glyph>>,
    instances: Vec<Instance>,
    fonts: FontSystem,
    swash: SwashCache,
    buffer: Buffer,
    /// Cell size in physical pixels.
    pub cell_w: f32,
    pub line_h: f32,
}

fn bytes<T: Copy>(v: &[T]) -> &[u8] {
    // Safe: only used with repr(C) structs of f32 without padding.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

impl TextRenderer {
    /// `scale` is the window's scale factor; theme sizes are logical pixels.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, text: &str, theme: &Theme, scale: f32) -> Self {
        let mut fonts = FontSystem::new();
        let line_h = (theme.line_height * scale).round();
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(theme.font_size * scale, line_h));
        buffer.set_size(None, None);
        buffer.set_text(text, &Attrs::new().family(Family::Monospace), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let cell_w = buffer
            .layout_runs()
            .flat_map(|r| r.glyphs.iter())
            .map(|g| g.w)
            .find(|w| *w > 0.0)
            .unwrap_or(theme.font_size * scale * 0.6);

        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Texel (0, 0) is opaque: solid rects sample it.
        write_atlas(queue, &atlas, 0, 0, 1, 1, &[255]);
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
        Self {
            pipeline,
            bind_group,
            uniforms,
            instance_buf: instance_buffer(device, 4096),
            atlas,
            shelf: (1, 0, 1),
            glyphs: HashMap::new(),
            instances: Vec::with_capacity(4096),
            fonts,
            swash: SwashCache::new(),
            buffer,
            cell_w,
            line_h,
        }
    }

    /// Draws the view into `target` (size in physical pixels) and submits.
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [f32; 2], view: &SpikeView, theme: &Theme, scale: f32) {
        let pad = (theme.padding * scale).round();
        let scroll_px = view.scroll.value * self.line_h;
        self.instances.clear();
        let cursor_y = pad + view.cursor_y.value * self.line_h - scroll_px;
        let solid = |rect, c| Instance { rect, uv: [0.0; 4], color: linear(c) };
        self.instances.push(solid([0.0, pad + view.row as f32 * self.line_h - scroll_px, size[0], self.line_h], theme.cursorline));
        self.instances.push(solid([pad + view.cursor_x.value * self.cell_w, cursor_y, self.cell_w, self.line_h], theme.cursor));

        let text = linear(theme.text);
        // shortcut: walks every layout run each frame; fine for the spike, M1 renders only visible rope lines.
        for run in self.buffer.layout_runs() {
            let y = pad + run.line_top - scroll_px;
            if y + self.line_h < 0.0 || y > size[1] {
                continue;
            }
            for g in run.glyphs {
                let p = g.physical((pad, pad + run.line_y - scroll_px), 1.0);
                let glyph = match self.glyphs.get(&p.cache_key) {
                    Some(g) => *g,
                    None => {
                        let g = rasterize(&mut self.swash, &mut self.fonts, queue, &self.atlas, &mut self.shelf, p.cache_key);
                        self.glyphs.insert(p.cache_key, g);
                        g
                    }
                };
                if let Some(gl) = glyph {
                    self.instances.push(Instance {
                        rect: [p.x as f32 + gl.left, p.y as f32 - gl.top, gl.w, gl.h],
                        uv: [gl.uv[0], gl.uv[1], gl.w, gl.h],
                        color: text,
                    });
                }
            }
        }

        if self.instance_buf.size() < std::mem::size_of_val(self.instances.as_slice()) as u64 {
            self.instance_buf = instance_buffer(device, self.instances.len().next_power_of_two());
        }
        queue.write_buffer(&self.instance_buf, 0, bytes(&self.instances));
        queue.write_buffer(&self.uniforms, 0, bytes(&[size[0], size[1], 0.0, 0.0]));

        let mut encoder = device.create_command_encoder(&Default::default());
        {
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
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instance_buf.slice(..));
            pass.draw(0..4, 0..self.instances.len() as u32);
        }
        queue.submit([encoder.finish()]);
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
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: None },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

/// Rasterizes into the atlas with a shelf packer. `shelf` is (x, y, row height).
/// shortcut: mask glyphs only (no color emoji) and no eviction when the atlas is full; fine for M0.
fn rasterize(swash: &mut SwashCache, fonts: &mut FontSystem, queue: &wgpu::Queue, atlas: &wgpu::Texture, shelf: &mut (u32, u32, u32), key: CacheKey) -> Option<Glyph> {
    let img = swash.get_image_uncached(fonts, key)?;
    let (w, h) = (img.placement.width, img.placement.height);
    if img.content != SwashContent::Mask || w == 0 || h == 0 {
        return None;
    }
    if shelf.0 + w > ATLAS {
        *shelf = (0, shelf.1 + shelf.2, 0);
    }
    if shelf.1 + h > ATLAS {
        return None;
    }
    let (x, y) = (shelf.0, shelf.1);
    write_atlas(queue, atlas, x, y, w, h, &img.data);
    *shelf = (x + w + 1, y, shelf.2.max(h + 1));
    Some(Glyph { uv: [x as f32, y as f32], left: img.placement.left as f32, top: img.placement.top as f32, w: w as f32, h: h as f32 })
}
