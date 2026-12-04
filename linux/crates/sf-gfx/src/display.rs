//! The spectrum and waterfall renderer.

use crate::wgpu;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

/// Waterfall rows are stored at full FFT resolution up to this many bins.
pub const MAX_ROW_BINS: usize = 262_144;
/// Most rows of history kept (more than any screen is tall).
const MAX_DEPTH: u64 = 4096;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
pub struct Uniforms {
    pub spec_rect: [f32; 4],
    pub wf_rect: [f32; 4],
    pub view: [f32; 4],
    pub levels: [f32; 4],
    pub bg_top: [f32; 4],
    pub bg_bottom: [f32; 4],
    pub line_col: [f32; 4],
    pub fill_col: [f32; 4],
    pub peak_col: [f32; 4],
    pub wf: [u32; 4],
    pub misc: [f32; 4],
    pub misc2: [f32; 4],
    pub persist: [u32; 4],
    pub misc3: [f32; 4],
    pub wf2: [u32; 4],
}

/// The waterfall's ring texture: rows are drawn into it once, as they arrive.
struct WaterfallTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
    size: (u32, u32),
}

/// The waterfall texture holds dB values (0.06 dB resolution at −100 dB).
const WF_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// What the display shows this frame.
#[derive(Clone, Copy, Debug)]
pub struct DisplayParams {
    /// Framebuffer-pixel rectangles: x, y, w, h.
    pub spectrum_rect: [f32; 4],
    pub waterfall_rect: [f32; 4],
    /// The view's lowest frequency and its span, Hz.
    pub view_start_hz: f64,
    pub view_span_hz: f64,
    pub wf_floor_db: f32,
    pub wf_range_db: f32,
    pub wf_gamma: f32,
    pub spec_top_db: f32,
    pub spec_bottom_db: f32,
    pub bg_top: [f32; 4],
    pub bg_bottom: [f32; 4],
    pub line: [f32; 4],
    pub fill: [f32; 4],
    pub peak: [f32; 4],
    pub line_width_px: f32,
    pub glow: f32,
    pub fill_on: bool,
    pub peak_on: bool,
    pub persistence_on: bool,
    /// Persistence decay per trace update (0–1).
    pub persistence_decay: f32,
    /// Framebuffer pixels per waterfall row.
    pub row_px: f32,
    pub time_s: f32,
}

pub struct DisplayRenderer {
    uniforms: Uniforms,
    uniform_buf: wgpu::Buffer,
    rows: wgpu::Buffer,
    meta: wgpu::Buffer,
    trace: wgpu::Buffer,
    trace_capacity: usize,
    colormap: wgpu::Buffer,
    persist: wgpu::Buffer,
    persist_size: (u32, u32),
    layout0: wgpu::BindGroupLayout,
    layout1: wgpu::BindGroupLayout,
    group0: wgpu::BindGroup,
    group1: wgpu::BindGroup,
    spectrum_pipeline: wgpu::RenderPipeline,
    waterfall_pipeline: wgpu::RenderPipeline,
    wf_tex_pipeline: wgpu::RenderPipeline,
    tex_layout: wgpu::BindGroupLayout,
    wf_tex: Option<WaterfallTexture>,
    /// The texture line holding the newest row.
    ring_top: u32,
    rows_pushed: u64,
    rows_drawn: u64,
    tex_key: u64,
    tex_dirty: bool,
    /// Waterfall lines drawn last frame (a full redraw draws every line).
    pub last_wf_lines: u32,
    pub full_redraws: u64,
    persist_pipeline: wgpu::ComputePipeline,
    depth: u32,
    row_bins: usize,
    budget: u64,
    head: u32,
    filled: u32,
    persist_dirty: bool,
    pending_persist: bool,
    packed: Vec<u32>,
}

impl DisplayRenderer {
    /// `budget_bytes` caps the waterfall's history buffer.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, budget_bytes: u64) -> Self {
        let row_bins = 65_536usize;
        let (depth, row_bytes) = Self::geometry(device, budget_bytes, row_bins);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("display"),
            source: wgpu::ShaderSource::Wgsl(include_str!("display.wgsl").into()),
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("display uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let storage = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let rows = storage("waterfall rows", row_bytes * depth as u64);
        let meta = storage("waterfall row meta", 16 * depth as u64);
        let trace_capacity = 4096;
        let trace = storage("trace", 16 * trace_capacity as u64);
        let colormap = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("colormap"),
            contents: bytemuck::cast_slice(&crate::colormap::Colormap::SubFloor.lut(None)),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let persist = storage("persistence", 4 * 64);

        let entry = |binding: u32, ty: wgpu::BindingType, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty,
            count: None,
        };
        let uniform_ty =
            wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let ro = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let rw = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let frag = wgpu::ShaderStages::FRAGMENT;
        let comp = wgpu::ShaderStages::COMPUTE;
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("display group 0"),
            entries: &[
                entry(0, uniform_ty, frag),
                entry(1, ro, frag),
                entry(2, ro, frag),
                entry(3, ro, frag),
                entry(4, ro, frag),
                entry(5, ro, frag),
            ],
        });
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("display group 1"),
            entries: &[entry(0, uniform_ty, comp), entry(1, ro, comp), entry(2, rw, comp)],
        });
        let render_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("display render"),
            bind_group_layouts: &[Some(&layout0)],
            immediate_size: 0,
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("waterfall texture"),
            entries: &[entry(
                0,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                frag,
            )],
        });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("waterfall blit"),
            bind_group_layouts: &[Some(&layout0), None, Some(&tex_layout)],
            immediate_size: 0,
        });
        let compute_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("display compute"),
            // Only group 1: group 0 holds the persistence buffer read-only for drawing.
            bind_group_layouts: &[None, Some(&layout1)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let spectrum_pipeline = pipeline("fs_spectrum", &render_layout, format);
        let waterfall_pipeline = pipeline("fs_waterfall_blit", &blit_layout, format);
        let wf_tex_pipeline = pipeline("fs_waterfall_tex", &render_layout, WF_FORMAT);
        let persist_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("persistence"),
            layout: Some(&compute_layout),
            module: &module,
            entry_point: Some("cs_persist"),
            compilation_options: Default::default(),
            cache: None,
        });

        let (group0, group1) = Self::groups(device, &layout0, &layout1, &uniform_buf, &rows, &meta, &trace, &colormap, &persist);
        Self {
            uniforms: Uniforms::default(),
            uniform_buf,
            rows,
            meta,
            trace,
            trace_capacity,
            colormap,
            persist,
            persist_size: (0, 0),
            layout0,
            layout1,
            group0,
            group1,
            spectrum_pipeline,
            waterfall_pipeline,
            wf_tex_pipeline,
            tex_layout,
            wf_tex: None,
            ring_top: 0,
            rows_pushed: 0,
            rows_drawn: 0,
            tex_key: 0,
            tex_dirty: true,
            last_wf_lines: 0,
            full_redraws: 0,
            persist_pipeline,
            depth,
            row_bins,
            budget: budget_bytes,
            head: 0,
            filled: 0,
            persist_dirty: true,
            pending_persist: false,
            packed: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn groups(
        device: &wgpu::Device,
        layout0: &wgpu::BindGroupLayout,
        layout1: &wgpu::BindGroupLayout,
        uniforms: &wgpu::Buffer,
        rows: &wgpu::Buffer,
        meta: &wgpu::Buffer,
        trace: &wgpu::Buffer,
        colormap: &wgpu::Buffer,
        persist: &wgpu::Buffer,
    ) -> (wgpu::BindGroup, wgpu::BindGroup) {
        fn e(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() }
        }
        let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display group 0"),
            layout: layout0,
            entries: &[e(0, uniforms), e(1, rows), e(2, meta), e(3, trace), e(4, colormap), e(5, persist)],
        });
        let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display group 1"),
            layout: layout1,
            entries: &[e(0, uniforms), e(1, trace), e(2, persist)],
        });
        (g0, g1)
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        let (g0, g1) = Self::groups(
            device,
            &self.layout0,
            &self.layout1,
            &self.uniform_buf,
            &self.rows,
            &self.meta,
            &self.trace,
            &self.colormap,
            &self.persist,
        );
        self.group0 = g0;
        self.group1 = g1;
    }

    /// History rows for rows of `bins`, within the budget: (depth, bytes per row).
    fn geometry(device: &wgpu::Device, budget: u64, bins: usize) -> (u32, u64) {
        let row_bytes = (bins.div_ceil(2) * 4) as u64;
        let max_binding = device.limits().max_storage_buffer_binding_size;
        let depth = (budget.min(max_binding) / row_bytes).clamp(64, MAX_DEPTH) as u32;
        (depth, row_bytes)
    }

    /// Makes room for rows of `bins` (a new FFT size): the history starts again.
    pub fn set_row_bins(&mut self, device: &wgpu::Device, bins: usize) {
        let bins = bins.clamp(2, MAX_ROW_BINS);
        if bins == self.row_bins {
            return;
        }
        let (depth, row_bytes) = Self::geometry(device, self.budget, bins);
        self.row_bins = bins;
        self.depth = depth;
        let storage = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        self.rows = storage("waterfall rows", row_bytes * depth as u64);
        self.meta = storage("waterfall row meta", 16 * depth as u64);
        self.rebind(device);
        self.clear_history();
    }

    /// Rows of history the waterfall keeps.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    pub fn history_bytes(&self) -> u64 {
        self.depth as u64 * (self.row_bins.div_ceil(2) * 4) as u64
    }

    pub fn set_colormap(&mut self, queue: &wgpu::Queue, lut: &[[f32; 4]; 1024]) {
        queue.write_buffer(&self.colormap, 0, bytemuck::cast_slice(lut));
    }

    /// Forgets the history (a new FFT size, for instance).
    pub fn clear_history(&mut self) {
        self.head = 0;
        self.filled = 0;
        self.tex_dirty = true;
    }

    /// Adds a waterfall row: `bins` in dB from `start_hz`, `bin_hz` apart.
    pub fn push_row(&mut self, queue: &wgpu::Queue, start_hz: f64, bin_hz: f64, bins: &[f32]) {
        let (bins, bin_hz) = if bins.len() > self.row_bins {
            let factor = bins.len().div_ceil(self.row_bins);
            let pooled: Vec<f32> = bins.chunks(factor).map(|c| c.iter().cloned().fold(f32::MIN, f32::max)).collect();
            (std::borrow::Cow::Owned(pooled), bin_hz * factor as f64)
        } else {
            (std::borrow::Cow::Borrowed(bins), bin_hz)
        };
        let n = bins.len();
        self.packed.clear();
        for pair in bins.chunks(2) {
            let a = half::f16::from_f32(pair[0]).to_bits() as u32;
            let b = half::f16::from_f32(*pair.get(1).unwrap_or(&pair[0])).to_bits() as u32;
            self.packed.push(a | (b << 16));
        }
        let row = self.head as u64;
        queue.write_buffer(&self.rows, row * (self.row_bins.div_ceil(2) * 4) as u64, bytemuck::cast_slice(&self.packed));
        let hi = start_hz as f32;
        let lo = (start_hz - hi as f64) as f32;
        queue.write_buffer(&self.meta, row * 16, bytemuck::cast_slice(&[hi, lo, bin_hz as f32, n as f32]));
        self.head = (self.head + 1) % self.depth;
        self.filled = (self.filled + 1).min(self.depth);
        self.rows_pushed += 1;
    }

    /// The live and peak traces, one entry per spectrum column: (live dB, peak dB).
    pub fn set_trace(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, columns: &[[f32; 4]]) {
        if columns.len() > self.trace_capacity {
            self.trace_capacity = columns.len().next_power_of_two();
            self.trace = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trace"),
                size: 16 * self.trace_capacity as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebind(device);
        }
        queue.write_buffer(&self.trace, 0, bytemuck::cast_slice(columns));
        self.pending_persist = true;
    }

    /// Clears the persistence picture (after a retune or a zoom).
    pub fn clear_persistence(&mut self) {
        self.persist_dirty = true;
    }

    /// Updates the uniforms and runs the persistence step; call once per frame before `draw`.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        p: &DisplayParams,
        timer: Option<&crate::timer::GpuTimer>,
    ) {
        let pw = p.spectrum_rect[2].max(1.0) as u32;
        let ph = p.spectrum_rect[3].max(1.0) as u32;
        if self.persist_size != (pw, ph) {
            self.persist_size = (pw, ph);
            self.persist = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("persistence"),
                size: 4 * (pw as u64 * ph as u64).max(16),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebind(device);
            self.persist_dirty = true;
        }
        if self.persist_dirty {
            encoder.clear_buffer(&self.persist, 0, None);
            self.persist_dirty = false;
        }
        // The waterfall texture: one line per row, sized to the waterfall.
        let tw = p.waterfall_rect[2].max(1.0) as u32;
        let th = p.waterfall_rect[3].max(1.0) as u32;
        if self.wf_tex.as_ref().is_none_or(|t| t.size != (tw, th)) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("waterfall"),
                size: wgpu::Extent3d { width: tw, height: th, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: WF_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("waterfall texture"),
                layout: &self.tex_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
            });
            self.wf_tex = Some(WaterfallTexture { _texture: texture, view, group, size: (tw, th) });
            self.tex_dirty = true;
        }
        // Anything that changes how every row looks means drawing them all again.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            // Levels and colours are applied when the texture is shown: only the view and the
            // history's shape matter here.
            (p.view_start_hz.to_bits(), p.view_span_hz.to_bits(), self.depth, self.row_bins).hash(&mut h);
            h.finish()
        };
        if key != self.tex_key {
            self.tex_key = key;
            self.tex_dirty = true;
        }
        let new_rows = self.rows_pushed - self.rows_drawn;
        self.rows_drawn = self.rows_pushed;
        // Line ranges to draw this frame.
        let mut lines: Vec<(u32, u32)> = Vec::new();
        if self.tex_dirty || new_rows >= th as u64 {
            self.ring_top = 0;
            lines.push((0, th));
            self.tex_dirty = false;
            self.full_redraws += 1;
        } else if new_rows > 0 {
            let k = new_rows as u32;
            self.ring_top = (self.ring_top + th - k) % th;
            let end = self.ring_top + k;
            if end <= th {
                lines.push((self.ring_top, k));
            } else {
                lines.push((self.ring_top, th - self.ring_top));
                lines.push((0, end - th));
            }
        }
        self.last_wf_lines = lines.iter().map(|l| l.1).sum();

        let hi = p.view_start_hz as f32;
        let lo = (p.view_start_hz - hi as f64) as f32;
        let decay = p.persistence_decay.clamp(0.0, 0.999);
        self.uniforms = Uniforms {
            spec_rect: p.spectrum_rect,
            wf_rect: p.waterfall_rect,
            view: [hi, lo, p.view_span_hz as f32, p.row_px.max(0.25)],
            levels: [p.wf_floor_db, p.wf_range_db.max(1.0), p.spec_top_db, p.spec_bottom_db],
            bg_top: p.bg_top,
            bg_bottom: p.bg_bottom,
            line_col: p.line,
            fill_col: p.fill,
            peak_col: p.peak,
            wf: [self.head, self.depth, self.row_bins.div_ceil(2) as u32, self.filled],
            misc: [p.line_width_px, p.time_s, 1.0, if p.persistence_on { 1.0 } else { 0.0 }],
            misc2: [if p.fill_on { 1.0 } else { 0.0 }, if p.peak_on { 1.0 } else { 0.0 }, p.glow, 1.0 - decay],
            persist: [pw, ph, 0, 0],
            misc3: [decay, 1.0, p.wf_gamma, 0.0],
            wf2: [self.ring_top, th, 0, 0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
        let mut timed = false;
        if !lines.is_empty()
            && let Some(t) = &self.wf_tex
        {
            timed = true;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("waterfall rows"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timer.and_then(|t| t.render_writes(0)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.wf_tex_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            for (start, count) in lines {
                pass.set_scissor_rect(0, start, tw, count);
                pass.draw(0..3, 0..1);
            }
        }
        if !timed && let Some(t) = timer {
            t.skip(encoder, 0);
        }
        if p.persistence_on && self.pending_persist {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("persistence"), timestamp_writes: None });
            pass.set_pipeline(&self.persist_pipeline);
            pass.set_bind_group(1, &self.group1, &[]);
            pass.dispatch_workgroups(pw.div_ceil(64), 1, 1);
        }
        self.pending_persist = false;
    }

    /// Draws the spectrum and the waterfall into their rectangles.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, target_size: [u32; 2]) {
        let draw = |pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, r: [f32; 4], tex: Option<&wgpu::BindGroup>| {
            let x = r[0].max(0.0);
            let y = r[1].max(0.0);
            let w = r[2].min(target_size[0] as f32 - x);
            let h = r[3].min(target_size[1] as f32 - y);
            if w < 1.0 || h < 1.0 {
                return;
            }
            pass.set_viewport(x, y, w, h, 0.0, 1.0);
            pass.set_scissor_rect(x as u32, y as u32, w as u32, h as u32);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            if let Some(g) = tex {
                pass.set_bind_group(2, g, &[]);
            }
            pass.draw(0..3, 0..1);
        };
        draw(pass, &self.spectrum_pipeline, self.uniforms.spec_rect, None);
        if let Some(t) = &self.wf_tex {
            draw(pass, &self.waterfall_pipeline, self.uniforms.wf_rect, Some(&t.group));
        }
        pass.set_viewport(0.0, 0.0, target_size[0] as f32, target_size[1] as f32, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, target_size[0], target_size[1]);
    }
}
