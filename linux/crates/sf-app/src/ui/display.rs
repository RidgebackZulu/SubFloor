//! The spectrum and waterfall: their layout inside the display glass, the overlays (scales,
//! passband, VFO, hover readout), and tuning with the pointer.
//!
//! Click tunes, the wheel tunes by the step (Ctrl or Shift + wheel zooms), dragging pans (or, at
//! full span, drags the band like a dial), dragging a passband edge sets the bandwidth, dragging
//! the scale strip resizes the split, and a double-click shows the whole span again.

use super::{Skin, c32, c32a, freq};
use crate::radio::Radio;
use crate::settings::Settings;
use egui::{Align2, CornerRadius, Id, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};

/// What the GPU needs to draw the display this frame.
pub struct DisplayOut {
    pub spectrum_px: [f32; 4],
    pub waterfall_px: [f32; 4],
    pub view_start_hz: f64,
    pub view_span_hz: f64,
    pub spec_top_db: f32,
    pub spec_bottom_db: f32,
    pub floor_db: f32,
    pub range_db: f32,
    /// The live and peak traces, one entry per spectrum pixel column.
    pub columns: Vec<[f32; 4]>,
    /// The view or the tuning moved: the persistence picture is stale.
    pub moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Pan,
    Edge { low: bool },
    Split,
}

pub fn span(s: &Settings) -> f64 {
    s.sample_rate / s.decimation.max(1) as f64
}

/// The view, absolute: (start, span) in Hz.
pub fn view(s: &Settings) -> (f64, f64) {
    let half = span(s) / 2.0;
    match s.view {
        Some((lo, hi)) if hi > lo => (s.center_hz + lo.max(-half), (hi.min(half) - lo.max(-half)).max(100.0)),
        _ => (s.center_hz - half, 2.0 * half),
    }
}

/// Sets the view (absolute Hz), kept inside what the radio captures.
pub fn set_view(s: &mut Settings, start: f64, width: f64) {
    let full = span(s);
    let width = width.clamp(full / 4096.0, full);
    if width >= full * 0.999 {
        s.view = None;
        return;
    }
    let lo = (start - s.center_hz).clamp(-full / 2.0, full / 2.0 - width);
    s.view = Some((lo, lo + width));
}

pub fn zoom(s: &mut Settings, factor: f64, around_hz: f64) {
    let (start, width) = view(s);
    let t = ((around_hz - start) / width).clamp(0.0, 1.0);
    let new_w = width * factor;
    set_view(s, around_hz - new_w * t, new_w);
}

/// Tunes the VFO; the centre follows when the VFO nears the edge of what the radio captures, and
/// the view follows the VFO.
pub fn tune(s: &mut Settings, hz: f64) {
    let hz = hz.clamp(10e3, 2e9);
    s.vfo_hz = hz;
    let full = span(s);
    let off = hz - s.center_hz;
    if off.abs() > full * 0.45 {
        s.center_hz = hz - off.signum() * full * 0.25;
    }
    let (start, width) = view(s);
    if s.view.is_some() && (hz < start || hz > start + width) {
        set_view(s, hz - width / 2.0, width);
    }
}

/// A notice when the RSP is wanted but not running: (what happened, what to do).
fn notice(s: &Settings, radio: &Radio) -> Option<(String, String)> {
    use crate::settings::Source;
    use sf_sdrplay::RspState;
    if s.source != Source::Rsp {
        return None;
    }
    let st = radio.rsp_status.as_ref()?;
    match &st.state {
        RspState::Unavailable { reason, fix } => Some((reason.clone(), fix.clone())),
        RspState::Connecting if st.since.elapsed().as_secs() >= 4 => {
            Some(("The SDRplay service is slow to answer".into(), "If this lasts, restart it: sudo systemctl restart sdrplay".into()))
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show(ui: &Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, radio: &Radio, changed: &mut bool) -> DisplayOut {
    let id = Id::unique("display");
    super::controls::well(skin, rect, 6.0, 7.0);
    let inner = rect.shrink(5.0);
    let axis_h = 18.0;
    let spec_h = ((inner.height() - axis_h) * s.split as f32).round();
    let spec = Rect::from_min_size(inner.min, vec2(inner.width(), spec_h));
    let axis = Rect::from_min_size(pos2(inner.left(), spec.bottom()), vec2(inner.width(), axis_h));
    let wf = Rect::from_min_max(pos2(inner.left(), axis.bottom()), inner.max);

    let (mut vstart, mut vspan) = view(s);
    let x_of = |hz: f64, vstart: f64, vspan: f64| inner.left() + ((hz - vstart) / vspan) as f32 * inner.width();
    let hz_at = |x: f32, vstart: f64, vspan: f64| vstart + ((x - inner.left()) / inner.width()) as f64 * vspan;
    let mut moved = false;

    // MARK: Input
    let response = ui.interact(inner, id, Sense::click_and_drag());
    let pointer = response.hover_pos();
    let (lo_off, hi_off) = s.mode.passband(s.bandwidth_hz);
    let edge_hit = |p: Pos2, vstart: f64, vspan: f64, vfo: f64| -> Option<bool> {
        if axis.contains(p) {
            return None;
        }
        let xl = x_of(vfo + lo_off, vstart, vspan);
        let xh = x_of(vfo + hi_off, vstart, vspan);
        if (p.x - xl).abs() < 5.0 && (xh - xl) > 10.0 {
            Some(true)
        } else if (p.x - xh).abs() < 5.0 && (xh - xl) > 10.0 {
            Some(false)
        } else {
            None
        }
    };
    if response.drag_started()
        && let Some(p) = response.interact_pointer_pos()
    {
        let mode = if axis.contains(p) {
            Drag::Split
        } else if let Some(low) = edge_hit(p, vstart, vspan, s.vfo_hz) {
            Drag::Edge { low }
        } else {
            Drag::Pan
        };
        ui.data_mut(|d| d.insert_temp(id.with("drag"), mode));
    }
    if response.dragged()
        && let Some(p) = response.interact_pointer_pos()
    {
        let mode = ui.data(|d| d.get_temp::<Drag>(id.with("drag"))).unwrap_or(Drag::Pan);
        let dx = response.drag_delta().x;
        match mode {
            Drag::Pan => {
                let dhz = -(dx / inner.width()) as f64 * vspan;
                if s.view.is_some() {
                    set_view(s, vstart + dhz, vspan);
                } else {
                    // At full span, drag the band under the VFO like turning a dial.
                    s.center_hz = (s.center_hz + dhz).max(1e5);
                    let half = span(s) / 2.0;
                    if (s.vfo_hz - s.center_hz).abs() > half * 0.95 {
                        s.vfo_hz = s.center_hz + (s.vfo_hz - s.center_hz).clamp(-half * 0.95, half * 0.95);
                    }
                }
                moved = true;
                *changed = true;
            }
            Drag::Edge { low } => {
                let hz = hz_at(p.x, vstart, vspan) - s.vfo_hz;
                let (min, max) = s.mode.bandwidth_range();
                let bw = match s.mode {
                    crate::settings::Mode::Usb => hz - 100.0,
                    crate::settings::Mode::Lsb => -hz - 100.0,
                    _ => 2.0 * if low { -hz } else { hz },
                };
                s.bandwidth_hz = bw.clamp(min, max).round();
                *changed = true;
            }
            Drag::Split => {
                let total = inner.height() - axis_h;
                s.split = (((p.y - inner.top()) / total) as f64).clamp(0.12, 0.85);
                *changed = true;
            }
        }
        (vstart, vspan) = view(s);
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
        && !axis.contains(p)
    {
        let hz = hz_at(p.x, vstart, vspan);
        let step = s.step_hz.max(1.0);
        tune(s, (hz / step).round() * step);
        *changed = true;
    }
    if response.double_clicked() {
        s.view = None;
        moved = true;
        *changed = true;
    }
    let (tune_notches, zoom_notches) = super::controls::wheel_split(ui, id, inner);
    if zoom_notches != 0.0 {
        let around = pointer.map(|p| hz_at(p.x, vstart, vspan)).unwrap_or(s.vfo_hz);
        zoom(s, 0.8f64.powf(zoom_notches as f64), around);
        moved = true;
        *changed = true;
        (vstart, vspan) = view(s);
    }
    if tune_notches != 0.0 {
        let step = s.step_hz.max(1.0);
        tune(s, ((s.vfo_hz / step).round() + tune_notches.round() as f64) * step);
        *changed = true;
        (vstart, vspan) = view(s);
    }
    // Cursor shapes: resize on the passband edges and the split, a cross elsewhere.
    if let Some(p) = pointer {
        let icon = if axis.contains(p) {
            egui::CursorIcon::ResizeVertical
        } else if edge_hit(p, vstart, vspan, s.vfo_hz).is_some() {
            egui::CursorIcon::ResizeHorizontal
        } else if response.dragged() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Crosshair
        };
        ui.ctx().set_cursor_icon(icon);
    }

    // MARK: The trace, per pixel column
    let spectrum_px = skin.px(spec);
    let waterfall_px = skin.px(wf);
    let width = spectrum_px[2].max(1.0) as usize;
    let mut columns = vec![[-300.0f32, -300.0, 0.0, 0.0]; width];
    if let Some(t) = &radio.trace {
        let n = t.bins.len();
        let start = t.start_hz();
        let bin = t.bin_hz();
        let px_hz = vspan / width as f64;
        for (x, col) in columns.iter_mut().enumerate() {
            let f0 = (vstart + x as f64 * px_hz - start) / bin;
            let f1 = f0 + px_hz / bin;
            let sample = |v: &[f32]| -> f32 {
                if f1 - f0 <= 1.0 {
                    let c = ((f0 + f1) * 0.5 - 0.5).clamp(0.0, (n - 1) as f64);
                    let i = c.floor() as usize;
                    let j = (i + 1).min(n - 1);
                    let t = (c - i as f64) as f32;
                    v[i] + (v[j] - v[i]) * t
                } else {
                    let i0 = f0.floor().max(0.0) as usize;
                    let i1 = (f1.ceil().max(0.0) as usize).min(n);
                    v.get(i0..i1).map(|s| s.iter().copied().fold(-300.0f32, f32::max)).unwrap_or(-300.0)
                }
            };
            if f1 > 0.0 && f0 < n as f64 {
                col[0] = sample(&t.bins);
                col[1] = if radio.peak.len() == n { sample(&radio.peak) } else { col[0] };
            }
        }
    }

    // Levels: with auto on, the floor follows the noise as drawn (each column shows the strongest
    // of the bins under it, so the floor is measured on the columns, not the bins).
    let floor = if s.auto_levels {
        let mut sample: Vec<f32> = columns.iter().map(|c| c[0]).filter(|v| *v > -299.0).collect();
        let key = id.with("floor");
        let prev: Option<f32> = ui.data(|d| d.get_temp(key));
        let f = if sample.len() > 8 {
            sample.sort_by(|a, b| a.total_cmp(b));
            let p = sample[sample.len() * 3 / 10];
            match prev {
                Some(old) if !moved => old + (p - old) * 0.06,
                _ => p,
            }
        } else {
            prev.unwrap_or(radio.noise_floor_db)
        };
        ui.data_mut(|d| d.insert_temp(key, f));
        s.floor_db = ((f - 2.0) as f64 * 2.0).round() / 2.0;
        f - 2.0
    } else {
        s.floor_db as f32
    };
    let range = s.range_db as f32;
    let spec_bottom = floor - 10.0;
    let spec_top = floor + range + 8.0;

    // MARK: Overlays
    let painter = ui.painter_at(inner);
    let pal = &skin.pal;
    let y_of = |db: f32| spec.top() + (spec_top - db) / (spec_top - spec_bottom) * spec.height();
    // dB grid.
    let db_step = if range > 70.0 { 20.0 } else { 10.0 };
    let mut db = (spec_bottom / db_step).ceil() * db_step;
    while db < spec_top {
        let y = y_of(db).round() + 0.5;
        painter.line_segment([pos2(spec.left(), y), pos2(spec.right(), y)], Stroke::new(1.0, c32a(pal.grid, 0.16)));
        painter.text(
            pos2(spec.left() + 5.0, y - 1.0),
            Align2::LEFT_BOTTOM,
            format!("{db:.0}"),
            egui::FontId::monospace(9.5),
            c32a(pal.grid, 0.75),
        );
        db += db_step;
    }
    // Frequency grid and the scale strip.
    painter.rect_filled(axis, CornerRadius::ZERO, c32(super::super::theme::mix(pal.display_bottom, [0.0; 3], 0.3)));
    let tick = freq::tick(vspan, (inner.width() / 110.0) as f64);
    let mut f = (vstart / tick).ceil() * tick;
    while f < vstart + vspan {
        let x = x_of(f, vstart, vspan).round() + 0.5;
        painter.line_segment([pos2(x, spec.top()), pos2(x, spec.bottom())], Stroke::new(1.0, c32a(pal.grid, 0.11)));
        painter.line_segment([pos2(x, axis.top()), pos2(x, axis.top() + 4.0)], Stroke::new(1.0, c32a(pal.grid, 0.8)));
        painter.text(
            pos2(x, axis.center().y + 2.0),
            Align2::CENTER_CENTER,
            freq::axis_label(f, tick),
            egui::FontId::monospace(10.0),
            c32a(pal.display_text, 0.85),
        );
        let minor = tick / 5.0;
        for k in 1..5 {
            let xm = x_of(f + minor * k as f64, vstart, vspan).round() + 0.5;
            painter.line_segment([pos2(xm, axis.top()), pos2(xm, axis.top() + 2.0)], Stroke::new(1.0, c32a(pal.grid, 0.45)));
        }
        f += tick;
    }
    // The passband, then the VFO.
    let xl = x_of(s.vfo_hz + lo_off, vstart, vspan);
    let xh = x_of(s.vfo_hz + hi_off, vstart, vspan).max(xl + 1.0);
    let band = |r: Rect, a: f32| painter.rect_filled(Rect::from_x_y_ranges(xl..=xh, r.y_range()), CornerRadius::ZERO, c32a(pal.accent, a));
    band(spec, 0.13);
    band(wf, 0.06);
    for x in [xl, xh] {
        painter.line_segment([pos2(x, spec.top()), pos2(x, spec.bottom())], Stroke::new(1.0, c32a(pal.accent, 0.45)));
    }
    let xv = x_of(s.vfo_hz, vstart, vspan).round() + 0.5;
    painter.line_segment([pos2(xv, spec.top()), pos2(xv, spec.bottom())], Stroke::new(1.6, c32a(pal.accent, 0.95)));
    painter.line_segment([pos2(xv, wf.top()), pos2(xv, wf.bottom())], Stroke::new(1.0, c32a(pal.accent, 0.35)));
    // A small flag with the mode at the top of the VFO line.
    let flag = Rect::from_min_size(pos2(xv + 2.0, spec.top() + 4.0), vec2(30.0, 14.0));
    painter.rect_filled(flag, CornerRadius::same(3), c32a(pal.accent, 0.85));
    painter.text(
        flag.center(),
        Align2::CENTER_CENTER,
        s.mode.label(),
        egui::FontId::new(9.0, egui::FontFamily::Name("label".into())),
        c32(pal.bg),
    );

    if s.view.is_some() {
        let full = span(s);
        painter.text(
            pos2(spec.right() - 8.0, spec.top() + 6.0),
            Align2::RIGHT_TOP,
            format!("ZOOM ×{:.1}  {}", full / vspan, freq::span(vspan)),
            egui::FontId::monospace(10.0),
            c32a(pal.display_text, 0.7),
        );
    }
    if radio.overloaded() {
        let r = Rect::from_min_size(pos2(spec.left() + 44.0, spec.top() + 6.0), vec2(80.0, 18.0));
        painter.rect_filled(r, CornerRadius::same(4), c32a(pal.red, 0.9));
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            "OVERLOAD",
            egui::FontId::new(9.5, egui::FontFamily::Name("label".into())),
            c32([1.0; 3]),
        );
    }
    // Why the RSP is not running, and what to do about it.
    if let Some((reason, fix)) = notice(s, radio) {
        let key = id.with("dismissed");
        let dismissed: Option<String> = ui.data(|d| d.get_temp(key));
        if dismissed.as_deref() != Some(reason.as_str()) {
            let w = (inner.width() - 120.0).min(760.0);
            let r = Rect::from_min_size(pos2(inner.center().x - w / 2.0, spec.top() + 30.0), vec2(w, 50.0));
            painter.rect_filled(r, CornerRadius::same(6), c32a(pal.display_bottom, 0.94));
            painter.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, c32a(pal.yellow, 0.8)), egui::StrokeKind::Inside);
            painter.rect_filled(Rect::from_min_size(r.min, vec2(4.0, r.height())), CornerRadius::same(2), c32(pal.yellow));
            painter.text(
                r.min + vec2(16.0, 9.0),
                Align2::LEFT_TOP,
                format!("{reason} — showing the demo band."),
                egui::FontId::proportional(13.0),
                c32(pal.display_text),
            );
            painter.text(r.min + vec2(16.0, 28.0), Align2::LEFT_TOP, &fix, egui::FontId::monospace(11.0), c32a(pal.display_text, 0.7));
            let close = Rect::from_center_size(pos2(r.right() - 18.0, r.top() + 16.0), vec2(22.0, 22.0));
            let resp = ui.interact(close, id.with("dismiss"), Sense::click());
            painter.text(
                close.center(),
                Align2::CENTER_CENTER,
                "×",
                egui::FontId::proportional(16.0),
                c32a(pal.display_text, if resp.hovered() { 1.0 } else { 0.6 }),
            );
            if resp.clicked() {
                ui.data_mut(|d| d.insert_temp(key, reason.clone()));
            }
        }
    }

    // The hover readout.
    if let Some(p) = pointer
        && !response.dragged()
    {
        let x = p.x.round() + 0.5;
        painter.line_segment([pos2(x, spec.top()), pos2(x, wf.bottom())], Stroke::new(1.0, c32a(pal.display_text, 0.22)));
        let hz = hz_at(p.x, vstart, vspan);
        let mut text = format!("{:.4} MHz", hz / 1e6);
        if spec.contains(p) {
            let db = spec_top - (p.y - spec.top()) / spec.height() * (spec_top - spec_bottom);
            text.push_str(&format!("   {db:.1} dB"));
        } else if wf.contains(p) {
            let rows = (p.y - wf.top()) * skin.ppp;
            let secs = rows / s.rows_per_sec.max(1.0) as f32;
            text.push_str(&format!("   −{secs:.1} s"));
        }
        let galley = painter.layout_no_wrap(text, egui::FontId::monospace(10.5), c32(pal.display_text));
        let mut pos = p + vec2(12.0, -24.0);
        if pos.x + galley.size().x + 12.0 > inner.right() {
            pos.x = p.x - galley.size().x - 18.0;
        }
        let r = Rect::from_min_size(pos, galley.size()).expand2(vec2(6.0, 3.0));
        painter.rect_filled(r, CornerRadius::same(4), c32a(pal.display_bottom, 0.88));
        painter.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, c32a(pal.accent, 0.4)), egui::StrokeKind::Inside);
        painter.galley(pos, galley, c32(pal.display_text));
    }

    DisplayOut {
        spectrum_px,
        waterfall_px,
        view_start_hz: vstart,
        view_span_hz: vspan,
        spec_top_db: spec_top,
        spec_bottom_db: spec_bottom,
        floor_db: floor,
        range_db: range,
        columns,
        moved,
    }
}
