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

pub struct WidgetRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    instances: wgpu::Buffer,
    capacity: usize,
    group: wgpu::BindGroup,
    count: u32,
}

impl WidgetRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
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
                compilation_options: Default::default(),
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
        Self { pipeline, layout, globals, instances, capacity, group, count: 0 }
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

    /// Uploads this frame's widgets.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: [u32; 2], scale: f32, time_s: f32, widgets: &[Widget]) {
        if widgets.len() > self.capacity {
            self.capacity = widgets.len().next_power_of_two();
            self.instances = Self::make_instances(device, self.capacity);
            self.group = Self::make_group(device, &self.layout, &self.globals, &self.instances);
        }
        let globals = Globals { screen: [size[0] as f32, size[1] as f32, scale, time_s] };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        if !widgets.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(widgets));
        }
        self.count = widgets.len() as u32;
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..6, 0..self.count);
    }
}
