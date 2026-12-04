//! GPU timing: timestamps around each stage of a frame, read back a frame or two later without
//! stalling. Shown in the stats overlay; needs the adapter's timestamp-query feature.

use crate::wgpu;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const STAGES: [&str; 4] = ["waterfall", "panel", "display", "ui"];

pub struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    period_ns: f32,
    /// Timestamps are being written this frame.
    active: bool,
    in_flight: bool,
    ready: Arc<AtomicBool>,
    /// Smoothed milliseconds per stage.
    pub ms: [f32; STAGES.len()],
}

impl GpuTimer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let count = (STAGES.len() * 2) as u32;
        let set = device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("timings"), ty: wgpu::QueryType::Timestamp, count });
        let size = 8 * count as u64;
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("timings resolve"),
            size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("timings readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Some(Self {
            set,
            resolve,
            readback,
            period_ns: queue.get_timestamp_period(),
            active: false,
            in_flight: false,
            ready: Arc::new(AtomicBool::new(false)),
            ms: [0.0; STAGES.len()],
        })
    }

    /// Call at the start of a frame: collects finished timings, and decides whether this frame is timed.
    pub fn begin_frame(&mut self, device: &wgpu::Device) {
        if self.in_flight {
            let _ = device.poll(wgpu::PollType::Poll);
            if self.ready.swap(false, Ordering::Acquire) {
                if let Ok(view) = self.readback.get_mapped_range(..) {
                    let t: &[u64] = bytemuck::cast_slice(&view);
                    for (i, ms) in self.ms.iter_mut().enumerate() {
                        let (a, b) = (t[2 * i], t[2 * i + 1]);
                        let now = if b > a { (b - a) as f32 * self.period_ns / 1e6 } else { 0.0 };
                        *ms += (now - *ms) * 0.2;
                    }
                }
                self.readback.unmap();
                self.in_flight = false;
            }
        }
        self.active = !self.in_flight;
    }

    pub fn render_writes(&self, stage: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.active.then(|| wgpu::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(2 * stage as u32),
            end_of_pass_write_index: Some(2 * stage as u32 + 1),
        })
    }

    /// Writes empty timestamps for a stage that had no pass this frame.
    pub fn skip(&self, encoder: &mut wgpu::CommandEncoder, stage: usize) {
        if self.active {
            let _ = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("timing"),
                timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                    query_set: &self.set,
                    beginning_of_pass_write_index: Some(2 * stage as u32),
                    end_of_pass_write_index: Some(2 * stage as u32 + 1),
                }),
            });
        }
    }

    /// Call after the frame's passes are encoded.
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.active {
            let n = (STAGES.len() * 2) as u32;
            encoder.resolve_query_set(&self.set, 0..n, &self.resolve, 0);
            encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, Some(8 * n as u64));
        }
    }

    /// Call after submitting the frame.
    pub fn after_submit(&mut self) {
        if self.active {
            let ready = self.ready.clone();
            self.readback.map_async(wgpu::MapMode::Read, .., move |r| {
                if r.is_ok() {
                    ready.store(true, Ordering::Release);
                }
            });
            self.in_flight = true;
            self.active = false;
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }
}
