//! The front-panel renderer: instanced, analytically drawn widgets (see widgets.wgsl).

use crate::wgpu;
use bytemuck::{Pod, Zeroable};

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Panel = 0,
    Well = 1,
    Knob = 2,
    Button = 3,
    Fader = 4,
    Meter = 5,
    Digit = 6,
    Lamp = 7,
    Screw = 8,
    Groove = 9,
}

/// One widget instance. Rectangles are in framebuffer pixels; colours are sRGB with alpha.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Widget {
    pub rect: [f32; 4],
    pub kind: [u32; 4],
    pub p: [f32; 4],
    pub c0: [f32; 4],
    pub c1: [f32; 4],
    pub c2: [f32; 4],
}

impl Widget {
    pub fn new(kind: Kind, rect: [f32; 4]) -> Self {
        Self { rect, kind: [kind as u32, 0, 0, 0], ..Default::default() }
    }
    pub fn p(mut self, p: [f32; 4]) -> Self {
        self.p = p;
        self
    }
    pub fn c0(mut self, c: [f32; 4]) -> Self {
        self.c0 = c;
        self
    }
    pub fn c1(mut self, c: [f32; 4]) -> Self {
        self.c1 = c;
        self
    }
    pub fn c2(mut self, c: [f32; 4]) -> Self {
        self.c2 = c;
        self
    }
    pub fn seed(mut self, seed: u32) -> Self {
        self.kind[2] = seed;
        self
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    screen: [f32; 4],
}

impl Kind {
    /// Parts of the faceplate that never move: drawn once into the cache.
    fn is_static(k: u32) -> bool {
        k == Kind::Panel as u32 || k == Kind::Well as u32 || k == Kind::Groove as u32 || k == Kind::Screw as u32
    }
}

struct Cache {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
    size: [u32; 2],
    key: u64,
}

pub struct WidgetRenderer {
    pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    cache_layout: wgpu::BindGroupLayout,
    cache: Option<Cache>,
    format: wgpu::TextureFormat,
    n_static: u32,
    /// Times the faceplate cache was redrawn.
    pub cache_redraws: u64,
    layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    instances: wgpu::Buffer,
    capacity: usize,
    group: wgpu::BindGroup,
    count: u32,
}

impl WidgetRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let levels = crate::levels(format);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("widgets"),
            source: wgpu::ShaderSource::Wgsl(include_str!("widgets.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("widgets"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("widgets"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("widgets"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions { constants: &[("LEVELS", levels)], ..Default::default() },
            }),
            multiview_mask: None,
            cache: None,
        });
        let cache_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("faceplate cache"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("faceplate blit"),
            bind_group_layouts: &[None, Some(&cache_layout)],
            immediate_size: 0,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("faceplate blit"),
            layout: Some(&blit_layout),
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
                entry_point: Some("fs_blit"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: wgpu::PipelineCompilationOptions { constants: &[("LEVELS", levels)], ..Default::default() },
            }),
            multiview_mask: None,
            cache: None,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widget globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let capacity = 256;
        let instances = Self::make_instances(device, capacity);
        let group = Self::make_group(device, &layout, &globals, &instances);
        Self {
            pipeline,
            blit_pipeline,
            cache_layout,
            cache: None,
            format,
            n_static: 0,
            cache_redraws: 0,
            layout,
            globals,
            instances,
            capacity,
            group,
            count: 0,
        }
    }

    fn make_instances(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widgets"),
            size: (capacity * std::mem::size_of::<Widget>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn make_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        globals: &wgpu::Buffer,
        instances: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("widgets"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: instances.as_entire_binding() },
            ],
        })
    }

    /// Uploads this frame's widgets, and redraws the faceplate cache when the faceplate changed.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        size: [u32; 2],
        scale: f32,
        time_s: f32,
        widgets: &[Widget],
        backdrop: [f32; 3],
    ) {
        // The faceplate first, then everything that moves.
        let mut ordered: Vec<Widget> = widgets.iter().filter(|w| Kind::is_static(w.kind[0])).copied().collect();
        self.n_static = ordered.len() as u32;
        ordered.extend(widgets.iter().filter(|w| !Kind::is_static(w.kind[0])).copied());
        if ordered.len() > self.capacity {
            self.capacity = ordered.len().next_power_of_two();
            self.instances = Self::make_instances(device, self.capacity);
            self.group = Self::make_group(device, &self.layout, &self.globals, &self.instances);
        }
        let globals = Globals { screen: [size[0] as f32, size[1] as f32, scale, time_s] };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        if !ordered.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&ordered));
        }
        self.count = ordered.len() as u32;

        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bytemuck::cast_slice::<Widget, u8>(&ordered[..self.n_static as usize]).hash(&mut h);
            (size, scale.to_bits(), backdrop.map(f32::to_bits)).hash(&mut h);
            h.finish()
        };
        if self.cache.as_ref().is_none_or(|c| c.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("faceplate"),
                size: wgpu::Extent3d { width: size[0].max(1), height: size[1].max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("faceplate cache"),
                layout: &self.cache_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
            });
            self.cache = Some(Cache { _texture: texture, view, group, size, key: key.wrapping_add(1) });
        }
        let cache = self.cache.as_mut().expect("cache");
        if cache.key != key {
            cache.key = key;
            self.cache_redraws += 1;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("faceplate"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &cache.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: backdrop[0] as f64,
                            g: backdrop[1] as f64,
                            b: backdrop[2] as f64,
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
            if self.n_static > 0 {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.group, &[]);
                pass.draw(0..6, 0..self.n_static);
            }
        }
    }

    /// Draws the cached faceplate, then the moving parts.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(c) = &self.cache {
            pass.set_pipeline(&self.blit_pipeline);
            pass.set_bind_group(1, &c.group, &[]);
            pass.draw(0..3, 0..1);
        }
        if self.count > self.n_static {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.draw(0..6, self.n_static..self.count);
        }
    }
}
