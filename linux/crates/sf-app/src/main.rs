//! SubFloor for Linux: a native, GPU-drawn receiver for the SDRplay RSP.

mod app;
mod bandplan;
mod bookmarks;
mod gpu;
mod hw;
mod listen;
mod modem;
mod playback;
mod radio;
mod rigctl;
mod scanner;
mod settings;
mod theme;
mod ui;
mod wav;

use app::{App, Gfx};
use settings::Settings;
use sf_gfx::wgpu;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use egui_winit::winit;

const USAGE: &str = "Usage: subfloor [options]

  --set KEY=VALUE        Change a setting for this run (e.g. --set fft_size=16384)
  --screenshot FILE.png  Render without a window and save a picture, then exit
  --size WxH             Screenshot size in points (default 1536x960)
  --scale N              Screenshot pixels per point (default 2)
  --seconds S            Run this long before the screenshot (default 4)
  --pointer X,Y          Put the pointer here for the screenshot (points)
  --event T:KIND:ARGS    Scripted input for screenshots, T seconds in: click:X,Y  drag:X1,Y1,X2,Y2
                         wheel:X,Y,N  zoom:X,Y,N (Ctrl+wheel)  swipe:X,Y,DX,DY (trackpad)  key:NAME or key:shift+NAME (repeatable)
  --probe-rsp            Report what the SDRplay API sees (service, version, devices), then exit
  --print-bandplan       Print the built-in band plan (to copy to ~/.config/subfloor/bandplan.toml)
  --version              Print the version
  -h, --help             This help

Environment: SUBFLOOR_GPU=low uses the integrated GPU; SUBFLOOR_THEME_DIR picks a theme folder.
Settings: ~/.config/subfloor/native.toml";

struct Args {
    screenshot: Option<String>,
    size: (f32, f32),
    scale: f32,
    seconds: f32,
    pointer: Option<(f32, f32)>,
    events: Vec<Scripted>,
}

/// One scripted input for headless runs.
#[derive(Clone, Debug)]
struct Scripted {
    at: f32,
    kind: String,
    args: Vec<f32>,
    name: String,
}

impl Scripted {
    fn parse(spec: &str) -> Option<Self> {
        let mut parts = spec.splitn(3, ':');
        let at = parts.next()?.parse().ok()?;
        let kind = parts.next()?.to_string();
        let rest = parts.next().unwrap_or("");
        let args = rest.split(',').filter_map(|v| v.parse().ok()).collect();
        Some(Self { at, kind, args, name: rest.to_string() })
    }

    /// The egui events this produces at run time `t` (the previous frame was at `prev`).
    fn events(&self, prev: f32, t: f32) -> Vec<egui::Event> {
        use egui::{Event, Modifiers, PointerButton, pos2};
        let a = &self.args;
        let crossed = |at: f32| prev < at && t >= at;
        let press = |p: egui::Pos2, down: bool| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed: down,
            modifiers: Modifiers::NONE,
        };
        let mut out = Vec::new();
        match self.kind.as_str() {
            "click" if a.len() >= 2 => {
                let p = pos2(a[0], a[1]);
                if crossed(self.at) {
                    out.push(Event::PointerMoved(p));
                    out.push(press(p, true));
                }
                if crossed(self.at + 0.05) {
                    out.push(press(p, false));
                }
            }
            "drag" if a.len() >= 4 => {
                let (p0, p1) = (pos2(a[0], a[1]), pos2(a[2], a[3]));
                if crossed(self.at) {
                    out.push(Event::PointerMoved(p0));
                    out.push(press(p0, true));
                }
                if t > self.at && prev < self.at + 0.5 {
                    let k = ((t - self.at) / 0.5).clamp(0.0, 1.0);
                    out.push(Event::PointerMoved(p0 + (p1 - p0) * k));
                }
                if crossed(self.at + 0.55) {
                    out.push(press(p1, false));
                }
            }
            "wheel" | "zoom" if a.len() >= 3 && crossed(self.at) => {
                let modifiers = if self.kind == "zoom" { Modifiers::CTRL } else { Modifiers::NONE };
                out.push(Event::PointerMoved(pos2(a[0], a[1])));
                out.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, a[2]),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers,
                });
            }
            // Two fingers on a trackpad: smooth scrolling, in points.
            "swipe" if a.len() >= 4 && crossed(self.at) => {
                out.push(Event::PointerMoved(pos2(a[0], a[1])));
                out.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(a[2], a[3]),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                });
            }
            "key" => {
                let (modifiers, name) = match self.name.strip_prefix("shift+") {
                    Some(n) => (Modifiers::SHIFT, n),
                    None => (Modifiers::NONE, self.name.as_str()),
                };
                if let Some(key) = egui::Key::from_name(name) {
                    for (at, down) in [(self.at, true), (self.at + 0.05, false)] {
                        if crossed(at) {
                            out.push(Event::Key { key, physical_key: None, pressed: down, repeat: false, modifiers });
                        }
                    }
                }
            }
            _ => {}
        }
        out
    }
}

fn main() {
    let mut settings = Settings::load();
    let mut args = Args { screenshot: None, size: (1536.0, 960.0), scale: 2.0, seconds: 4.0, pointer: None, events: Vec::new() };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().unwrap_or_else(|| fail(&format!("{name} needs a value")));
        match a.as_str() {
            "--set" => {
                let v = value("--set");
                if let Err(e) = settings.set(&v) {
                    fail(&format!("--set {v}: {e}"));
                }
            }
            "--screenshot" => args.screenshot = Some(value("--screenshot")),
            "--size" => {
                let v = value("--size");
                let (w, h) = v.split_once('x').unwrap_or_else(|| fail("--size WxH"));
                args.size = (w.parse().unwrap_or_else(|_| fail("--size WxH")), h.parse().unwrap_or_else(|_| fail("--size WxH")));
            }
            "--scale" => args.scale = value("--scale").parse().unwrap_or_else(|_| fail("--scale N")),
            "--seconds" => args.seconds = value("--seconds").parse().unwrap_or_else(|_| fail("--seconds S")),
            "--pointer" => {
                let v = value("--pointer");
                let (x, y) = v.split_once(',').unwrap_or_else(|| fail("--pointer X,Y"));
                args.pointer = Some((x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0)));
            }
            "--event" => {
                let v = value("--event");
                args.events.push(Scripted::parse(&v).unwrap_or_else(|| fail(&format!("--event {v}"))));
            }
            "--probe-rsp" => {
                print!("{}", sf_sdrplay::probe());
                return;
            }
            "--print-bandplan" => {
                print!("{}", bandplan::BUILT_IN);
                return;
            }
            "--version" => {
                println!("SubFloor {} (native)", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            other => fail(&format!("unknown option {other}")),
        }
    }
    if let Some(path) = args.screenshot.clone() {
        if let Err(e) = screenshot(settings, &args, &path) {
            fail(&e);
        }
        return;
    }
    let event_loop = EventLoop::new().unwrap_or_else(|e| fail(&format!("no display: {e}")));
    // Sleep between events. Each frame asks for the next one, and the compositor paces them (on
    // Wayland, by its frame callbacks). Polling instead spins a core flat out between frames,
    // which on a laptop heats it until it throttles.
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut handler = Handler { settings: Some(settings), running: None };
    if let Err(e) = event_loop.run_app(&mut handler) {
        fail(&format!("{e}"));
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("subfloor: {msg}\n\n{USAGE}");
    std::process::exit(2)
}

// MARK: The window

struct Handler {
    settings: Option<Settings>,
    running: Option<Running>,
}

struct Running {
    window: Arc<Window>,
    last_draw_end: Option<std::time::Instant>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gfx: Gfx,
    app: App,
    egui: egui_winit::State,
}

impl ApplicationHandler for Handler {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let Some(settings) = self.settings.take() else { return };
        match start(el, settings) {
            Ok(r) => self.running = Some(r),
            Err(e) => {
                eprintln!("subfloor: {e}");
                el.exit();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.running.as_mut() else { return };
        let _ = r.egui.on_window_event(&r.window, &event);
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                r.app.shutdown();
                // Drop the surface before the window goes, and draw nothing more.
                self.running = None;
                el.exit();
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    r.config.width = size.width;
                    r.config.height = size.height;
                    r.surface.configure(&r.gfx.device, &r.config);
                }
            }
            WindowEvent::RedrawRequested => {
                draw(r);
                r.window.request_redraw();
            }
            _ => {}
        }
    }
}

fn start(el: &ActiveEventLoop, settings: Settings) -> Result<Running, String> {
    use winit::platform::wayland::WindowAttributesExtWayland;
    use winit::platform::x11::WindowAttributesExtX11;
    let mut attrs = Window::default_attributes()
        .with_title("SubFloor")
        .with_inner_size(winit::dpi::LogicalSize::new(1536.0, 960.0))
        .with_min_inner_size(winit::dpi::LogicalSize::new(1280.0, 780.0));
    attrs = WindowAttributesExtWayland::with_name(attrs, "subfloor", "subfloor");
    attrs = WindowAttributesExtX11::with_name(attrs, "subfloor", "SubFloor");
    let window = Arc::new(el.create_window(attrs).map_err(|e| format!("could not open a window: {e}"))?);
    let instance = gpu::instance(Some(Box::new(el.owned_display_handle())));
    let surface = instance.create_surface(window.clone()).map_err(|e| format!("could not draw in the window: {e}"))?;
    let adapter = gpu::adapter(&instance, Some(&surface))?;
    let (device, queue) = gpu::device(&adapter)?;
    let size = window.inner_size();
    let mut config =
        surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).ok_or("the GPU cannot draw in this window")?;
    // egui and SubFloor's shaders write sRGB values directly: a non-sRGB framebuffer. 10 bits per
    // channel when the desktop shows 10 (else the compositor would cut it to 8 without dithering).
    let caps = surface.get_capabilities(&adapter);
    let ten = gpu::wants_10bit(&settings.color_depth) && caps.formats.contains(&wgpu::TextureFormat::Rgb10a2Unorm);
    config.format = if ten {
        wgpu::TextureFormat::Rgb10a2Unorm
    } else {
        caps.formats
            .iter()
            .copied()
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .unwrap_or(caps.formats[0])
    };
    config.present_mode = wgpu::PresentMode::AutoVsync;
    config.desired_maximum_frame_latency = 1;
    surface.configure(&device, &config);
    let adapter_text = format!("{}{}", gpu::describe(&adapter), if ten { "   10-bit" } else { "" });
    let gfx = Gfx { device, queue, format: config.format, adapter: adapter_text, discrete: gpu::discrete(&adapter), headless: false };
    let app = App::new(&gfx, settings);
    let egui = egui_winit::State::new(
        app.ctx.clone(),
        egui::ViewportId::ROOT,
        &window,
        Some(window.scale_factor() as f32),
        None,
        Some(gfx.device.limits().max_texture_dimension_2d as usize),
    );
    window.request_redraw();
    Ok(Running { window, last_draw_end: None, surface, config, gfx, app, egui })
}

fn draw(r: &mut Running) {
    if let Some(end) = r.last_draw_end {
        let between = end.elapsed().as_secs_f32() * 1000.0;
        r.app.between_ms += (between - r.app.between_ms) * 0.1;
    }
    let t_acquire = std::time::Instant::now();
    let acquired = r.surface.get_current_texture();
    let acquire_ms = t_acquire.elapsed().as_secs_f32() * 1000.0;
    r.app.acquire_ms += (acquire_ms - r.app.acquire_ms) * 0.1;
    let frame = match acquired {
        wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            r.surface.configure(&r.gfx.device, &r.config);
            return;
        }
        _ => return,
    };
    let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
    let input = r.egui.take_egui_input(&r.window);
    let ppp = r.window.scale_factor() as f32;
    let size = [r.config.width, r.config.height];
    let mut encoder = r.gfx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
    let platform = r.app.frame(&r.gfx, input, size, ppp, &mut encoder);
    r.app.render(&r.gfx, encoder, &view, size);
    r.window.pre_present_notify();
    let t_present = std::time::Instant::now();
    r.gfx.queue.present(frame);
    r.app.present_ms += (t_present.elapsed().as_secs_f32() * 1000.0 - r.app.present_ms) * 0.1;
    r.egui.handle_platform_output(&r.window, platform);
    r.last_draw_end = Some(std::time::Instant::now());
}

// MARK: Headless

/// Runs SubFloor without a window for a few seconds and saves what it would show.
fn screenshot(settings: Settings, args: &Args, path: &str) -> Result<(), String> {
    let instance = gpu::instance(None);
    let adapter = gpu::adapter(&instance, None)?;
    let (device, queue) = gpu::device(&adapter)?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let gfx = Gfx { device, queue, format, adapter: gpu::describe(&adapter), discrete: gpu::discrete(&adapter), headless: true };
    eprintln!("subfloor: rendering on {}", gfx.adapter);
    let size = [(args.size.0 * args.scale) as u32, (args.size.1 * args.scale) as u32];
    let texture = gfx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut app = App::new(&gfx, settings);
    app.autosave = false;
    let started = std::time::Instant::now();
    let mut frames = 0;
    let mut prev_t = -1.0f32;
    while started.elapsed().as_secs_f32() < args.seconds || frames < 3 {
        let t = started.elapsed().as_secs_f32();
        let mut input = egui::RawInput {
            // In interface points, which the app's fit-to-window zoom makes larger than the window's.
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(args.size.0, args.size.1) / app.ctx.zoom_factor())),
            time: Some(started.elapsed().as_secs_f64()),
            focused: true,
            ..Default::default()
        };
        for e in &args.events {
            let ev = e.events(prev_t, t);
            if e.kind == "zoom" && !ev.is_empty() {
                input.events.push(egui::Event::ModifiersChanged(egui::Modifiers::CTRL));
                input.events.extend(ev);
                input.events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            } else {
                input.events.extend(ev);
            }
        }
        if let Some((x, y)) = args.pointer
            && input.events.is_empty()
        {
            input.events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
        }
        prev_t = t;
        let mut encoder = gfx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let _ = app.frame(&gfx, input, size, args.scale, &mut encoder);
        app.render(&gfx, encoder, &view, size);
        let _ = gfx.device.poll(wgpu::PollType::wait_indefinitely());
        frames += 1;
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    // Read the picture back.
    let bytes_per_row = (size[0] * 4).div_ceil(256) * 256;
    let buffer = gfx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: bytes_per_row as u64 * size[1] as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gfx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(size[1]) },
        },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
    gfx.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |_| {});
    let _ = gfx.device.poll(wgpu::PollType::wait_indefinitely());
    let data = buffer.get_mapped_range(..).map_err(|e| format!("reading the picture back: {e:?}"))?;
    let mut pixels = Vec::with_capacity((size[0] * size[1] * 4) as usize);
    for row in 0..size[1] as usize {
        let start = row * bytes_per_row as usize;
        pixels.extend_from_slice(&data[start..start + size[0] as usize * 4]);
    }
    let file = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), size[0], size[1]);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&pixels)).map_err(|e| e.to_string())?;
    eprintln!("subfloor: {frames} frames, saved {path}");
    if std::env::var("SUBFLOOR_PRINT_SETTINGS").is_ok() {
        println!("{}", toml::to_string(&app.settings).unwrap_or_default());
    }
    app.shutdown_without_saving();
    Ok(())
}
