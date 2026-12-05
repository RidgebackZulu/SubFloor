//! One SubFloor window: the settings, the radio, the theme, and each frame's layout and drawing.

use crate::radio::Radio;
use crate::settings::{Mode, Settings, SideTab};
use crate::theme::Theme;
use crate::ui::{self, Palette, Skin, c32, c32a, display, panel, rgba};
use egui::{Align2, Id, Key, Rect, pos2, vec2};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use sf_gfx::colormap::Colormap;
use sf_gfx::display::{DisplayParams, DisplayRenderer};
use sf_gfx::wgpu;
use sf_gfx::widgets::WidgetRenderer;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The smallest window, in points, the panel is laid out for at full size.
const DESIGN_W: f32 = 1400.0;
const DESIGN_H: f32 = 950.0;

pub struct Gfx {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    pub adapter: String,
    pub discrete: bool,
    /// Rendering without a window (no audio either).
    pub headless: bool,
}

pub struct App {
    pub settings: Settings,
    pub radio: Radio,
    pub ctx: egui::Context,
    theme: Theme,
    theme_fingerprint: String,
    theme_checked: Instant,
    pal: Palette,
    egui_renderer: Renderer,
    widgets: WidgetRenderer,
    display: DisplayRenderer,
    colormap: String,
    fft_size: usize,
    last_tuning: (f64, f64),
    dirty_since: Option<Instant>,
    started: Instant,
    last_frame: Instant,
    fps: f32,
    cpu_ms: f32,
    show_help: bool,
    pub adapter: String,
    /// Save the settings as they change (off for headless runs).
    pub autosave: bool,
    timer: Option<sf_gfx::timer::GpuTimer>,
    hw: crate::hw::HwMonitor,
    /// Milliseconds spent waiting for the next frame from the compositor, and presenting it.
    pub acquire_ms: f32,
    pub present_ms: f32,
    /// Milliseconds between frames that SubFloor does not spend itself (the event loop waiting for
    /// the compositor to ask for the next frame).
    pub between_ms: f32,
    render_ms: f32,
    pending_paint: Option<Paint>,
    plan: crate::bandplan::BandPlan,
    bookmarks: crate::bookmarks::Bookmarks,
    /// When each waterfall row arrived (Unix seconds), the newest last.
    row_times: std::collections::VecDeque<f64>,
    /// The tab K, O or D left, to go back to when pressed again.
    prev_tab: SideTab,
    /// The radio's tuning while a file plays as the source (restored afterwards, and what is saved).
    stash: Option<Tuning>,
    /// Why a recording could not be played.
    pub notice: Option<String>,
    /// The rigctld-compatible server, while it is on.
    rig: Option<crate::rigctl::RigServer>,
    /// The sound server's outputs, listed in the background, and when they were last listed.
    sinks: Arc<Mutex<(Vec<sf_audio::sinks::Sink>, Option<Instant>)>>,
    pub scanner: crate::scanner::Scanner,
    /// What the scanner's channels were made from.
    scan_key: String,
}

/// The parts of the settings an IQ file takes over while it plays.
#[derive(Clone, Debug)]
struct Tuning {
    center_hz: f64,
    sample_rate: f64,
    decimation: u32,
    vfo_hz: f64,
    view: Option<(f64, f64)>,
}

impl Tuning {
    fn of(s: &Settings) -> Self {
        Self { center_hz: s.center_hz, sample_rate: s.sample_rate, decimation: s.decimation, vfo_hz: s.vfo_hz, view: s.view }
    }

    fn restore(&self, s: &mut Settings) {
        s.center_hz = self.center_hz;
        s.sample_rate = self.sample_rate;
        s.decimation = self.decimation;
        s.vfo_hz = self.vfo_hz;
        s.view = self.view;
    }
}

/// One frame laid out and ready to draw.
struct Paint {
    primitives: Vec<egui::ClippedPrimitive>,
    textures: egui::TexturesDelta,
    screen: ScreenDescriptor,
}

impl App {
    pub fn new(gfx: &Gfx, settings: Settings) -> Self {
        let ctx = egui::Context::default();
        // One layout pass per frame: the panel has fixed positions, and its controls act on input
        // as they see it (a second pass would act twice).
        ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
        install_fonts(&ctx);
        let theme = Theme::load();
        let pal = Palette::from_theme(&theme);
        style(&ctx, &pal);
        let radio = Radio::new(&settings, gfx.headless);
        let egui_renderer = Renderer::new(&gfx.device, gfx.format, RendererOptions::default());
        let widgets = WidgetRenderer::new(&gfx.device, gfx.format);
        // Waterfall history: generous on a discrete GPU, modest on an integrated one.
        let budget = if gfx.discrete { 512u64 << 20 } else { 256u64 << 20 };
        let mut display = DisplayRenderer::new(&gfx.device, gfx.format, budget);
        display.set_row_bins(&gfx.device, settings.fft_size);
        let mut app = Self {
            last_tuning: (settings.center_hz, settings.sample_rate),
            fft_size: settings.fft_size,
            colormap: String::new(),
            settings,
            radio,
            ctx,
            theme_fingerprint: Theme::fingerprint(),
            theme,
            theme_checked: Instant::now(),
            pal,
            egui_renderer,
            widgets,
            display,
            dirty_since: None,
            started: Instant::now(),
            last_frame: Instant::now(),
            fps: 60.0,
            cpu_ms: 0.0,
            show_help: false,
            adapter: gfx.adapter.clone(),
            autosave: true,
            timer: sf_gfx::timer::GpuTimer::new(&gfx.device, &gfx.queue),
            hw: crate::hw::HwMonitor::new(),
            acquire_ms: 0.0,
            present_ms: 0.0,
            between_ms: 0.0,
            render_ms: 0.0,
            pending_paint: None,
            plan: crate::bandplan::BandPlan::load(),
            bookmarks: crate::bookmarks::Bookmarks::load(),
            row_times: std::collections::VecDeque::new(),
            prev_tab: SideTab::Radio,
            stash: None,
            notice: None,
            rig: None,
            sinks: Arc::new(Mutex::new((Vec::new(), None))),
            scanner: crate::scanner::Scanner::new(),
            scan_key: String::new(),
        };
        if let Some(e) = &app.plan.error {
            eprintln!("subfloor: the band plan was not read, so the built-in one is used: {e}");
        }
        app.update_colormap(&gfx.queue);
        app
    }

    /// The scanner: its channels kept current, tuning by hand stops it, and it steps on.
    fn scan(&mut self) {
        use crate::scanner::{Channel, ScanSource};
        let s = &self.settings;
        let key = match s.scan.source {
            ScanSource::Range => format!("range {} {} {}", s.scan.start_hz, s.scan.stop_hz, s.scan.step_hz),
            ScanSource::Bookmarks => {
                let mut k = format!("bookmarks {:?}", s.scan.skip_groups);
                for b in &self.bookmarks.list {
                    k.push_str(&format!(" {}{:?}{:?}", b.frequency_hz, b.group, b.mode));
                }
                k
            }
        };
        if key != self.scan_key {
            self.scan_key = key;
            let channels: Vec<Channel> = match s.scan.source {
                ScanSource::Range => crate::scanner::range(s.scan.start_hz, s.scan.stop_hz, s.scan.step_hz),
                ScanSource::Bookmarks => {
                    let mut list: Vec<Channel> = self
                        .bookmarks
                        .list
                        .iter()
                        .filter(|b| !s.scan.skip_groups.contains(&ui::scan::group_key(b.group.as_deref())))
                        .map(|b| Channel { hz: b.frequency_hz, mode: Some((b.mode, b.bandwidth_hz)), name: b.name.clone() })
                        .collect();
                    list.sort_by(|a, b| a.hz.total_cmp(&b.hz));
                    list
                }
            };
            // Carry on from where it is.
            let at = self.scanner.channels.get(self.scanner.index).map(|c| c.hz);
            self.scanner.index = at.and_then(|hz| channels.iter().position(|c| c.hz == hz)).unwrap_or(0);
            self.scanner.channels = channels;
            if self.scanner.running() && self.scanner.channels.is_empty() {
                self.scanner.stop(Some("nothing to scan"));
            }
        }
        if !self.scanner.running() {
            return;
        }
        // A channel asked for from the panel or the keys (start, skip, lockout) is tuned first.
        self.scan_tune();
        if self.scanner.tuned_hz.is_some_and(|t| (t - self.settings.vfo_hz).abs() > 0.5) {
            self.scanner.stop(Some("stopped: tuned by hand"));
            return;
        }
        let now = crate::scanner::now();
        let open = self.radio.listener.squelch_open.load(std::sync::atomic::Ordering::Relaxed);
        self.scanner.tick(now, open, &self.settings.scan);
        self.scan_tune();
    }

    /// Tunes the channel the scanner asked for, if any.
    fn scan_tune(&mut self) {
        let Some(c) = self.scanner.pending.take() else { return };
        let s = &mut self.settings;
        let centre = s.center_hz;
        if let Some((mode, bw)) = c.mode {
            s.mode = mode;
            let (lo, hi) = mode.bandwidth_range();
            s.bandwidth_hz = bw.clamp(lo, hi);
        }
        display::tune(s, c.hz);
        // A retune of the radio takes longer to settle.
        self.scanner.settle_s = if s.center_hz != centre { 0.25 } else { 0.0 };
        self.scanner.tuned_hz = Some(s.vfo_hz);
        self.radio.apply(&self.settings);
        self.dirty_since.get_or_insert(Instant::now());
    }

    /// Links to other programs: the rigctl server is started, stopped and moved as the settings
    /// say; what its clients asked for is applied, and the radio's state published to them.
    fn links(&mut self) {
        let s = &mut self.settings;
        let want = s.rigctl_on.then_some((s.rigctl_port, s.rigctl_any));
        let have = self.rig.as_ref().map(|r| (r.port, r.any));
        if want != have {
            self.rig = want.map(|(port, any)| crate::rigctl::RigServer::start(port, any, self.rig_state()));
        }
        let Some(rig) = &self.rig else { return };
        let mut moved = false;
        for c in rig.commands() {
            let s = &mut self.settings;
            match c {
                crate::rigctl::RigCommand::SetFreq(hz) => display::tune(s, hz),
                crate::rigctl::RigCommand::SetMode(mode, passband) => {
                    s.mode = mode;
                    let (lo, hi) = mode.bandwidth_range();
                    s.bandwidth_hz = passband.unwrap_or(mode.default_bandwidth()).clamp(lo, hi);
                }
                crate::rigctl::RigCommand::SetVolume(v) => s.volume = v,
            }
            moved = true;
        }
        if moved {
            self.radio.apply(&self.settings);
            self.dirty_since.get_or_insert(Instant::now());
        }
        let state = self.rig_state();
        if let Some(rig) = &self.rig {
            rig.publish(state);
        }
    }

    fn rig_state(&self) -> crate::rigctl::RigState {
        let s = &self.settings;
        let dbm = self.radio.level_db as f64 - 10.0 - self.radio.gain_db(s);
        crate::rigctl::RigState {
            freq_hz: s.vfo_hz,
            mode: s.mode,
            passband_hz: s.bandwidth_hz,
            strength_db: (dbm + 73.0).round(),
            af: s.volume,
            alias: None,
        }
    }

    fn update_colormap(&mut self, queue: &wgpu::Queue) {
        let map = Colormap::ALL.into_iter().find(|c| c.label() == self.settings.colormap).unwrap_or(Colormap::SubFloor);
        let p = &self.pal;
        let stops = [crate::theme::mix(p.display_bottom, [0.0; 3], 0.4), p.accent, p.green, p.yellow, p.red, [1.0, 0.97, 0.94]];
        self.display.set_colormap(queue, &map.lut(Some(&stops)));
        self.colormap = self.settings.colormap.clone();
    }

    fn check_theme(&mut self, queue: &wgpu::Queue) {
        if self.theme_checked.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.theme_checked = Instant::now();
        let fp = Theme::fingerprint();
        if fp != self.theme_fingerprint {
            self.theme_fingerprint = fp;
            self.theme = Theme::load();
            self.pal = Palette::from_theme(&self.theme);
            style(&self.ctx, &self.pal);
            self.update_colormap(queue);
        }
    }

    /// Lays out one frame. `size` is in framebuffer pixels.
    pub fn frame(
        &mut self,
        gfx: &Gfx,
        mut input: egui::RawInput,
        size: [u32; 2],
        ppp: f32,
        encoder: &mut wgpu::CommandEncoder,
    ) -> egui::PlatformOutput {
        let t0 = Instant::now();
        if let Some(t) = &mut self.timer {
            t.begin_frame(&gfx.device);
        }
        if self.settings.show_perf {
            self.hw.update();
        }
        let dt = t0.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = t0;
        if dt > 0.0 {
            self.fps += (1.0 / dt - self.fps) * 0.05;
        }
        self.check_theme(&gfx.queue);
        self.radio.poll(&self.settings);
        self.links();
        self.scan();

        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        // The panel is laid out for at least DESIGN_W × DESIGN_H points; a smaller window (a tiled
        // one, say) shows all of it, scaled down, rather than spilling controls over each other.
        let logical = (size[0] as f32 / ppp, size[1] as f32 / ppp);
        let fit = (logical.0 / DESIGN_W).min(logical.1 / DESIGN_H).clamp(0.55, 1.0);
        if (self.ctx.zoom_factor() - fit).abs() > 1e-3 {
            self.ctx.set_zoom_factor(fit);
        }
        let ppp = ppp * self.ctx.zoom_factor();
        let time = self.started.elapsed().as_secs_f32();
        let mut skin = Skin::new(ppp, self.pal.clone());
        let mut changed = false;
        let mut colormap_changed = false;
        let mut out: Option<display::DisplayOut> = None;

        let perf_lines = self.perf_lines(size);
        let settings = &mut self.settings;
        let radio = &self.radio;
        let theme_name = self.theme.name.clone();
        let fps = self.fps;
        let mut show_help = self.show_help;
        let mut prev_tab = self.prev_tab;
        let mut actions: Vec<ui::recordings::Action> = Vec::new();
        let notice = self.notice.clone();
        let rig_status = self.rig.as_ref().map(|r| r.status());
        // The outputs are listed while the RADIO tab shows them, every 5 s, off the window's thread.
        let sinks = {
            let mut l = self.sinks.lock().unwrap();
            if settings.side_tab == SideTab::Radio && l.1.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                l.1 = Some(Instant::now());
                let shared = self.sinks.clone();
                std::thread::spawn(move || {
                    let list = sf_audio::sinks::list();
                    shared.lock().unwrap().0 = list;
                });
            }
            l.0.clone()
        };
        let plan = &self.plan;
        let bookmarks = &mut self.bookmarks;
        let scanner = &mut self.scanner;
        let row_times = &self.row_times;
        let full = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            let mut add_bookmark = false;
            keyboard(&ctx, settings, radio, &mut changed, scanner, &mut show_help, &mut prev_tab, &mut add_bookmark);
            if add_bookmark {
                ui::bookmarks::add_here(&ctx, settings, bookmarks, plan);
                if settings.side_tab != SideTab::List {
                    prev_tab = settings.side_tab;
                    settings.side_tab = SideTab::List;
                }
            }
            let screen = ui.max_rect();
            let top = Rect::from_min_size(screen.min, vec2(screen.width(), panel::TOP_H));
            let status = Rect::from_min_max(pos2(screen.left(), screen.bottom() - panel::STATUS_H), screen.max);
            let side = Rect::from_min_max(pos2(screen.right() - panel::SIDE_W, top.bottom()), pos2(screen.right(), status.top()));
            // The receiver and, above it, the view bar share one faceplate.
            let rx = Rect::from_min_max(pos2(screen.left(), status.top() - panel::RX_H - panel::VIEW_H), pos2(side.left(), status.top()));
            let view_bar = Rect::from_min_size(rx.min, vec2(rx.width(), panel::VIEW_H));
            let disp = Rect::from_min_max(pos2(screen.left() + 8.0, top.bottom() + 8.0), pos2(side.left() - 8.0, rx.top() - 6.0));
            panel::receiver(ui, &mut skin, rx, settings, radio, &mut changed);
            panel::view_bar(ui, &mut skin, view_bar, settings, &mut changed);
            panel::top(ui, &mut skin, top, settings, radio, &mut changed);
            panel::status(ui, &mut skin, status, settings, radio, &theme_name, fps, &mut show_help);
            let transport_rect = ui::recordings::transport_rect(disp);
            let mut covered = Vec::new();
            if radio.playback.is_some() {
                covered.push(transport_rect);
            }
            let scan = scanner.running().then(|| {
                let signal = matches!(scanner.state, crate::scanner::State::Stopped { .. } | crate::scanner::State::Hang { .. });
                let what = match scanner.state {
                    crate::scanner::State::Held => "HELD",
                    _ if signal => "STOPPED",
                    _ => "",
                };
                (format!("SCAN {what}").trim().to_string(), signal)
            });
            let mut ov = display::Overlays { plan, bookmarks, row_times, covered, scan };
            out = Some(display::show(ui, &mut skin, disp, settings, radio, &mut ov, &mut changed));
            if radio.playback.is_some() {
                ui::recordings::transport(ui, &skin, transport_rect, radio, &mut actions);
            }
            let links = ui::side::Links { rig: rig_status.clone(), sinks: &sinks };
            let extras = ui::side::Extras { bookmarks, plan, notice: notice.as_deref(), actions: &mut actions, links, scanner };
            ui::side::show(ui, &mut skin, side, settings, radio, extras, &mut changed, &mut colormap_changed);
            if settings.show_perf {
                perf_overlay(ui, &skin, disp, &perf_lines);
            }
            if show_help {
                help_overlay(ui, &skin, disp);
            }
        });
        self.show_help = show_help;
        self.prev_tab = prev_tab;
        let out = out.expect("display laid out");
        for a in actions {
            self.act(a);
            changed = true;
        }
        // While a file plays, the tuning is the file's: the centre and the rate cannot move.
        if let Some(p) = &self.radio.playback {
            let s = &mut self.settings;
            s.center_hz = p.center_hz;
            s.sample_rate = p.info.rate;
            s.decimation = 1;
            let half = p.info.rate / 2.0;
            s.vfo_hz = s.vfo_hz.clamp(p.center_hz - half, p.center_hz + half);
        }

        // Push changes to the radio and the analyzer.
        if changed {
            self.radio.apply(&self.settings);
            self.dirty_since.get_or_insert(Instant::now());
        }
        if colormap_changed || self.colormap != self.settings.colormap {
            self.update_colormap(&gfx.queue);
        }
        if self.settings.fft_size != self.fft_size {
            self.fft_size = self.settings.fft_size;
            self.display.set_row_bins(&gfx.device, self.fft_size);
            self.row_times.clear();
        }
        let tuning = (self.settings.center_hz, self.settings.sample_rate / self.settings.decimation as f64);
        if tuning != self.last_tuning || out.moved {
            self.last_tuning = tuning;
            self.display.clear_persistence();
        }
        if let Some(t) = self.dirty_since
            && t.elapsed() > Duration::from_secs(2)
            && self.autosave
        {
            // While a file plays, the radio's own tuning is what is kept.
            let mut keep = self.settings.clone();
            if let Some(t) = &self.stash {
                t.restore(&mut keep);
            }
            keep.save();
            self.dirty_since = None;
        }

        // The GPU side: new waterfall rows, the trace, the uniforms.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        for row in std::mem::take(&mut self.radio.new_rows) {
            self.display.push_row(&gfx.queue, row.start_hz(), row.bin_hz(), &row.bins);
            self.row_times.push_back(now);
        }
        while self.row_times.len() > self.display.depth() as usize {
            self.row_times.pop_front();
        }
        self.display.set_trace(&gfx.device, &gfx.queue, &out.columns);
        let p = &self.pal;
        let s = &self.settings;
        let params = DisplayParams {
            spectrum_rect: out.spectrum_px,
            waterfall_rect: out.waterfall_px,
            view_start_hz: out.view_start_hz,
            view_span_hz: out.view_span_hz,
            wf_floor_db: out.floor_db,
            wf_range_db: out.range_db,
            wf_gamma: s.gamma as f32,
            spec_top_db: out.spec_top_db,
            spec_bottom_db: out.spec_bottom_db,
            bg_top: rgba(p.display_top, 1.0),
            bg_bottom: rgba(p.display_bottom, 1.0),
            line: rgba(p.trace, 1.0),
            fill: rgba(p.accent, 0.24),
            peak: rgba(p.yellow, 0.85),
            line_width_px: 1.5 * ppp,
            glow: 0.7,
            fill_on: s.fill,
            peak_on: s.peak_hold,
            persistence_on: s.persistence,
            persistence_decay: (-1.0 / (60.0 * s.persistence_s.max(0.1))).exp() as f32,
            row_px: 1.0,
            time_s: time,
        };
        self.display.prepare(&gfx.device, &gfx.queue, encoder, &params, self.timer.as_ref());
        self.widgets.prepare(&gfx.device, &gfx.queue, encoder, size, ppp, time, &skin.widgets, self.pal.backdrop);

        let primitives = self.ctx.tessellate(full.shapes, full.pixels_per_point);
        // A frame that was laid out but never drawn still owes its texture updates.
        let mut textures = match self.pending_paint.take() {
            Some(mut old) => std::mem::take(&mut old.textures),
            None => egui::TexturesDelta::default(),
        };
        textures.append(full.textures_delta);
        self.pending_paint = Some(Paint { primitives, textures, screen: ScreenDescriptor { size_in_pixels: size, pixels_per_point: ppp } });
        self.cpu_ms += (t0.elapsed().as_secs_f32() * 1000.0 - self.cpu_ms) * 0.1;
        full.platform_output
    }

    /// Carries out a request from the recordings browser or the transport.
    fn act(&mut self, a: ui::recordings::Action) {
        use ui::recordings::Action;
        self.notice = None;
        match a {
            Action::PlayIq(path) => {
                let before = self.stash.clone().unwrap_or_else(|| Tuning::of(&self.settings));
                match self.radio.start_playback(&path, self.settings.center_hz) {
                    Ok(()) => {
                        self.stash = Some(before);
                        if let Some(p) = &self.radio.playback {
                            let s = &mut self.settings;
                            let inside = (s.vfo_hz - p.center_hz).abs() < p.info.rate / 2.0;
                            s.center_hz = p.center_hz;
                            s.sample_rate = p.info.rate;
                            s.decimation = 1;
                            s.view = None;
                            if !inside {
                                s.vfo_hz = p.center_hz;
                            }
                        }
                    }
                    Err(e) => self.notice = Some(format!("{}: {e}", path.display())),
                }
            }
            Action::StopIq => {
                self.radio.stop_playback(&self.settings);
                if let Some(t) = self.stash.take() {
                    t.restore(&mut self.settings);
                }
            }
            Action::PlayAudio(path) => {
                if let Err(e) = self.radio.play_audio(&path) {
                    self.notice = Some(format!("{}: {e}", path.display()));
                }
            }
            Action::StopAudio => self.radio.stop_audio(),
        }
    }

    /// Draws the frame laid out by `frame` into `target`.
    pub fn render(&mut self, gfx: &Gfx, mut encoder: wgpu::CommandEncoder, target: &wgpu::TextureView, size: [u32; 2]) {
        let Some(mut paint) = self.pending_paint.take() else { return };
        for (id, deltas) in &paint.textures.set {
            for delta in deltas.iter() {
                self.egui_renderer.update_texture(&gfx.device, &gfx.queue, *id, delta);
            }
        }
        let extra = self.egui_renderer.update_buffers(&gfx.device, &gfx.queue, &mut encoder, &paint.primitives, &paint.screen);
        let t0 = Instant::now();
        let b = self.pal.backdrop;
        // Three passes (panel, display, interface), so each can be timed on the GPU.
        let clear = wgpu::LoadOp::Clear(wgpu::Color { r: b[0] as f64, g: b[1] as f64, b: b[2] as f64, a: 1.0 });
        for stage in 1..=3usize {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(sf_gfx::timer::STAGES[stage]),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: if stage == 1 { clear } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self.timer.as_ref().and_then(|t| t.render_writes(stage)),
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            match stage {
                1 => self.widgets.draw(&mut pass),
                2 => self.display.draw(&mut pass, size),
                _ => self.egui_renderer.render(&mut pass, &paint.primitives, &paint.screen),
            }
        }
        if let Some(t) = &self.timer {
            t.resolve(&mut encoder);
        }
        gfx.queue.submit(extra.into_iter().chain(std::iter::once(encoder.finish())));
        if let Some(t) = &mut self.timer {
            t.after_submit();
        }
        for id in &paint.textures.free {
            self.egui_renderer.free_texture(id);
        }
        paint.textures.clear();
        self.render_ms += (t0.elapsed().as_secs_f32() * 1000.0 - self.render_ms) * 0.1;
    }

    fn perf_lines(&self, size: [u32; 2]) -> Vec<String> {
        let st = self.radio.stats;
        vec![
            format!("GPU      {}", self.adapter),
            format!("FRAME    {:.0} fps   {}×{} px", self.fps, size[0], size[1]),
            format!(
                "CPU ms   layout {:.2}   submit {:.2}   wait for frame {:.1}   present {:.1}",
                self.cpu_ms, self.render_ms, self.acquire_ms, self.present_ms
            ),
            format!(
                "BETWEEN  {:.1} ms waiting for the compositor to ask for a frame{}",
                self.between_ms,
                if self.between_ms > 40.0 { "  (the desktop is slow: check SENSORS)" } else { "" }
            ),
            match &self.timer {
                Some(t) => format!("GPU ms   waterfall {:.2}   panel {:.2}   display {:.2}   ui {:.2}", t.ms[0], t.ms[1], t.ms[2], t.ms[3]),
                None => "GPU ms   (this GPU has no timestamp queries)".into(),
            },
            format!(
                "REDRAWS  waterfall {} lines + {} columns last frame, {} full   faceplate {}",
                self.display.last_wf_lines, self.display.last_wf_columns, self.display.full_redraws, self.widgets.cache_redraws
            ),
            format!("SOURCE   {:.3} MS/s   load {:.0} %   dropped {}", st.samples_per_s / 1e6, st.source_load * 100.0, st.dropped_samples),
            format!("FFT      {} pt   {:.0}/s   frames dropped {}", self.settings.fft_size, st.ffts_per_s, st.dropped_frames),
            format!("HISTORY  {} rows   {:.0} MB on the GPU", self.display.depth(), self.display.history_bytes() as f64 / 1048576.0),
            format!("FLOOR    {:.1} dBFS   level {:.1} dBFS", self.radio.noise_floor_db, self.radio.level_db),
            format!("SENSORS  {}", if self.hw.line.is_empty() { "…" } else { &self.hw.line }),
        ]
    }

    /// Stops the radio without touching the saved settings (headless runs).
    pub fn shutdown_without_saving(&mut self) {
        self.radio.shutdown();
    }

    pub fn shutdown(&mut self) {
        self.settings.save();
        self.radio.shutdown();
    }
}

/// K, O and D open their tab, or go back to the one they left when it is open already.
fn switch_tab(s: &mut Settings, prev: &mut SideTab, tab: SideTab) {
    if s.side_tab == tab {
        s.side_tab = if *prev == tab { SideTab::Radio } else { *prev };
    } else {
        *prev = s.side_tab;
        s.side_tab = tab;
    }
}

/// Keys that work anywhere except while typing.
#[allow(clippy::too_many_arguments)]
fn keyboard(
    ctx: &egui::Context,
    s: &mut Settings,
    radio: &crate::radio::Radio,
    changed: &mut bool,
    scanner: &mut crate::scanner::Scanner,
    help: &mut bool,
    prev_tab: &mut SideTab,
    add_bookmark: &mut bool,
) {
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    let held_shift = ctx.input(|i| i.modifiers.shift);
    let pressed: Vec<(Key, bool)> = ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, modifiers.shift || held_shift)),
                _ => None,
            })
            .collect()
    });
    for (key, shift) in pressed {
        let step = s.step_hz.max(1.0) * if shift { 10.0 } else { 1.0 };
        let mut c = true;
        match key {
            Key::Space => s.running = !s.running,
            Key::ArrowRight => display::tune(s, ((s.vfo_hz / step).round() + 1.0) * step),
            Key::ArrowLeft => display::tune(s, ((s.vfo_hz / step).round() - 1.0) * step),
            Key::ArrowUp => display::tune(s, ((s.vfo_hz / (step * 10.0)).round() + 1.0) * step * 10.0),
            Key::ArrowDown => display::tune(s, ((s.vfo_hz / (step * 10.0)).round() - 1.0) * step * 10.0),
            Key::PageUp | Key::Period => {
                s.center_hz += display::span(s) / 2.0;
                display::tune(s, s.vfo_hz + display::span(s) / 2.0);
            }
            Key::PageDown | Key::Comma => {
                s.center_hz -= display::span(s) / 2.0;
                display::tune(s, s.vfo_hz - display::span(s) / 2.0);
            }
            Key::M => {
                let i = Mode::ALL.iter().position(|m| *m == s.mode).unwrap_or(0);
                s.mode = Mode::ALL[(i + if shift { Mode::ALL.len() - 1 } else { 1 }) % Mode::ALL.len()];
                s.bandwidth_hz = s.mode.default_bandwidth();
            }
            Key::OpenBracket | Key::CloseBracket => {
                let (lo, hi) = s.mode.bandwidth_range();
                let k = if key == Key::CloseBracket { 1.12 } else { 1.0 / 1.12 };
                s.bandwidth_hz = (s.bandwidth_hz * k).clamp(lo, hi).round();
            }
            Key::Z => display::zoom(s, 0.5, s.vfo_hz),
            Key::X => display::zoom(s, 2.0, s.vfo_hz),
            Key::Num0 => s.view = None,
            Key::C => display::centre(s),
            Key::P => s.peak_hold = !s.peak_hold,
            Key::Q => s.squelch_on = !s.squelch_on,
            Key::N => s.nr_on = !s.nr_on,
            Key::U => s.mute = !s.mute,
            Key::Minus => s.volume = (s.volume - 0.05).max(0.0),
            Key::Equals | Key::Plus => s.volume = (s.volume + 0.05).min(1.0),
            Key::V => s.persistence = !s.persistence,
            Key::A => s.auto_levels = !s.auto_levels,
            Key::F => {
                ctx.data_mut(|d| {
                    d.insert_temp(Id::unique("vfd").with("edit"), String::new());
                });
            }
            Key::F12 | Key::I => s.show_perf = !s.show_perf,
            Key::F1 | Key::Questionmark | Key::Slash => *help = !*help,
            Key::B => *add_bookmark = true,
            Key::K => switch_tab(s, prev_tab, SideTab::List),
            Key::O => switch_tab(s, prev_tab, SideTab::Rec),
            Key::D => switch_tab(s, prev_tab, SideTab::Decode),
            Key::S if shift => {
                if scanner.running() {
                    scanner.advance(crate::scanner::now(), &s.scan);
                }
            }
            Key::S => ui::scan::toggle(s, scanner),
            Key::R if shift => panel::toggle_iq_recording(radio),
            Key::R => panel::toggle_audio_recording(radio),
            Key::L => s.show_bands = !s.show_bands,
            Key::T => s.show_times = !s.show_times,
            Key::Escape => *help = false,
            _ => c = false,
        }
        *changed |= c;
    }
}

fn perf_overlay(ui: &egui::Ui, skin: &Skin, disp: Rect, lines: &[String]) {
    let painter = ui.painter();
    let font = egui::FontId::monospace(10.5);
    let w = lines.iter().map(|l| painter.layout_no_wrap(l.clone(), font.clone(), egui::Color32::WHITE).size().x).fold(0.0, f32::max);
    let r = Rect::from_min_size(disp.min + vec2(14.0, 30.0), vec2(w + 20.0, lines.len() as f32 * 15.0 + 14.0));
    painter.rect_filled(r, 6.0, c32a(skin.pal.display_bottom, 0.9));
    painter.rect_stroke(r, 6.0, egui::Stroke::new(1.0, c32a(skin.pal.accent, 0.5)), egui::StrokeKind::Inside);
    for (i, l) in lines.iter().enumerate() {
        painter.text(r.min + vec2(10.0, 8.0 + i as f32 * 15.0), Align2::LEFT_TOP, l, font.clone(), c32(skin.pal.display_text));
    }
}

fn help_overlay(ui: &egui::Ui, skin: &Skin, disp: Rect) {
    let keys = [
        ("Space", "start / stop the radio"),
        ("← →", "tune by the step (Shift ×10)"),
        ("↑ ↓", "tune by ten steps"),
        (", .", "move half a span down / up (or PgDn PgUp)"),
        ("F", "type a frequency (14.074, 7074k, +5k)"),
        ("M", "next mode (Shift: previous)"),
        ("− = U", "volume down / up, mute"),
        ("Q N", "squelch, noise reduction"),
        ("[ ]", "narrower / wider bandwidth"),
        ("Z X 0 C", "zoom in / out / whole span / centre the VFO"),
        ("Two fingers", "on a trackpad: up/down zoom, sideways pan"),
        ("P V A", "peak hold / persistence / auto levels"),
        ("B", "bookmark the VFO (opens it in LIST)"),
        ("K O D", "the LIST, REC and DECODE tabs (again: back)"),
        ("S ⇧S", "scan / skip to the next channel"),
        ("R ⇧R", "record audio / record IQ"),
        ("L T", "band plan / UTC time marks"),
        ("I", "performance figures (or click STATS below)"),
        ("Click", "tune;  wheel tunes, Ctrl+wheel zooms"),
        ("Drag", "pan;  passband edges set the bandwidth"),
        ("Knobs", "drag up/down (Shift fine), wheel, double-click resets"),
    ];
    let painter = ui.painter();
    let r = Rect::from_center_size(disp.center(), vec2(470.0, keys.len() as f32 * 20.0 + 50.0));
    painter.rect_filled(r, 8.0, c32a(skin.pal.display_bottom, 0.95));
    painter.rect_stroke(r, 8.0, egui::Stroke::new(1.0, c32a(skin.pal.accent, 0.6)), egui::StrokeKind::Inside);
    skin.silk(painter, pos2(r.center().x, r.top() + 12.0), Align2::CENTER_TOP, "KEYS AND POINTER", 10.0, skin.pal.accent);
    for (i, (k, d)) in keys.iter().enumerate() {
        let y = r.top() + 40.0 + i as f32 * 20.0;
        painter.text(pos2(r.left() + 20.0, y), Align2::LEFT_TOP, *k, egui::FontId::monospace(11.5), c32(skin.pal.accent));
        painter.text(pos2(r.left() + 120.0, y), Align2::LEFT_TOP, *d, egui::FontId::proportional(12.0), c32(skin.pal.display_text));
    }
}

/// The desktop's fonts (Omarchy sets them through fontconfig): its sans for the panel lettering, its
/// monospace for numbers. egui's own fonts stay as fallbacks.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let find = |pattern: &str| -> Option<Vec<u8>> {
        let out = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        if !(path.ends_with(".ttf") || path.ends_with(".otf")) {
            return None;
        }
        std::fs::read(path).ok()
    };
    let mut label = Vec::new();
    for (name, pattern) in [("sf-label", "sans-serif:weight=200"), ("sf-label-bold", "sans-serif:bold")] {
        if let Some(bytes) = find(pattern) {
            fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            label.push(name.to_string());
            break;
        }
    }
    if let Some(bytes) = find("sans-serif") {
        fonts.font_data.insert("sf-sans".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "sf-sans".into());
    }
    if let Some(bytes) = find("monospace") {
        fonts.font_data.insert("sf-mono".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(egui::FontFamily::Monospace).or_default().insert(0, "sf-mono".into());
    }
    let mut label_family = label;
    label_family.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(egui::FontFamily::Name("label".into()), label_family);
    ctx.set_fonts(fonts);
}

fn style(ctx: &egui::Context, p: &Palette) {
    let mut v = if p.light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = egui::Color32::TRANSPARENT;
    v.window_fill = ui::c32(p.face);
    v.extreme_bg_color = ui::c32(p.glass);
    v.override_text_color = Some(ui::c32(p.face_text));
    v.selection.bg_fill = ui::c32a(p.accent, 0.45);
    v.selection.stroke = egui::Stroke::new(1.0, ui::c32(p.accent));
    v.text_cursor.stroke = egui::Stroke::new(2.0, ui::c32(p.vfd));
    ctx.set_visuals(v);
}
