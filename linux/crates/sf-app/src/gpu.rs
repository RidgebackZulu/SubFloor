//! The GPU: picking the adapter and the device, for a window or for headless rendering.

use sf_gfx::wgpu;

pub fn instance(display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>) -> wgpu::Instance {
    let mut desc = match display {
        Some(d) => wgpu::InstanceDescriptor::new_with_display_handle_from_env(d),
        None => wgpu::InstanceDescriptor::new_without_display_handle_from_env(),
    };
    if std::env::var("WGPU_BACKEND").is_err() {
        desc.backends = wgpu::Backends::VULKAN | wgpu::Backends::GL;
    }
    wgpu::Instance::new(desc)
}

/// The discrete GPU by default (the Radeon on a MacBook Pro); `SUBFLOOR_GPU=low` picks the
/// integrated one.
pub fn adapter(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<wgpu::Adapter, String> {
    let power = match std::env::var("SUBFLOOR_GPU").as_deref() {
        Ok("low") | Ok("integrated") => wgpu::PowerPreference::LowPower,
        _ => wgpu::PowerPreference::HighPerformance,
    };
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: power,
        force_fallback_adapter: false,
        compatible_surface: surface,
        apply_limit_buckets: false,
    }))
    .map_err(|e| format!("no usable GPU ({e}); is Vulkan installed (vulkan-radeon / vulkan-intel)?"))
}

pub fn device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    let have = adapter.limits();
    let limits = wgpu::Limits {
        max_storage_buffer_binding_size: have.max_storage_buffer_binding_size.min(512 << 20),
        max_buffer_size: have.max_buffer_size.min(512 << 20),
        max_texture_dimension_2d: have.max_texture_dimension_2d.min(16_384),
        ..wgpu::Limits::default()
    };
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("subfloor"),
        // GPU timings for the stats, where the GPU offers them.
        required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
        required_limits: limits,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .map_err(|e| format!("could not open the GPU: {e}"))
}

pub fn describe(adapter: &wgpu::Adapter) -> String {
    let info = adapter.get_info();
    format!("{} ({:?}, {})", info.name, info.backend, info.driver)
}

pub fn discrete(adapter: &wgpu::Adapter) -> bool {
    adapter.get_info().device_type == wgpu::DeviceType::DiscreteGpu
}

/// Whether to draw in 10 bits per channel: `color_depth` "10" or "8", or "auto": when Hyprland
/// shows a monitor in a 10-bit format (`bitdepth, 10` in its monitor line).
pub fn wants_10bit(color_depth: &str) -> bool {
    match color_depth {
        "10" => true,
        "8" => false,
        _ => std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() && hyprland_10bit(),
    }
}

fn hyprland_10bit() -> bool {
    let Ok(out) = std::process::Command::new("hyprctl").args(["monitors", "-j"]).output() else { return false };
    let Ok(monitors) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return false };
    monitors.as_array().is_some_and(|ms| ms.iter().any(|m| m["currentFormat"].as_str().is_some_and(|f| f.contains("2101010"))))
}
