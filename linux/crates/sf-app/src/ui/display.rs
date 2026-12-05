//! The spectrum and waterfall: their layout inside the display glass, the overlays (scales,
//! passband, VFO, hover readout), and tuning with the pointer.
//!
//! Click tunes, the wheel tunes by the step (Ctrl or Shift + wheel zooms), dragging pans (or, at
//! full span, drags the band like a dial), dragging a passband edge sets the bandwidth, dragging
//! the scale strip resizes the split, and a double-click shows the whole span again.
//!
//! Overlays: the band plan along the bottom of the spectrum (click a band to go there), bookmark
//! flags (click one to tune it), and UTC time marks down the waterfall.

use super::{Skin, c32, c32a, freq};
use crate::bandplan::{Band, BandPlan};
use crate::bookmarks::{Bookmark, Bookmarks};
use crate::radio::Radio;
use crate::settings::{Mode, Settings};
use egui::{Align2, CornerRadius, Id, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::collections::VecDeque;

/// What the overlays draw from.
pub struct Overlays<'a> {
    pub plan: &'a BandPlan,
    pub bookmarks: &'a mut Bookmarks,
    /// When each waterfall row arrived (Unix seconds), the newest last.
    pub row_times: &'a VecDeque<f64>,
    /// Parts of the display under other panels: the pointer there is not the display's.
    pub covered: Vec<Rect>,
    /// The scanner's badge: its text, and whether it is stopped on a signal.
    pub scan: Option<(String, bool)>,
}

/// The band plan strip's height, points.
const STRIP_H: f32 = 15.0;
/// How quickly a zoom eases into place, seconds.
const ZOOM_EASE_S: f64 = 0.04;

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

/// Moves the view by `dhz`; at full span, moves the band under the VFO like turning a dial.
pub fn pan(s: &mut Settings, dhz: f64, vstart: f64, vspan: f64) {
    if s.view.is_some() {
        set_view(s, vstart + dhz, vspan);
    } else {
        s.center_hz = (s.center_hz + dhz).max(1e5);
        let half = span(s) / 2.0;
        if (s.vfo_hz - s.center_hz).abs() > half * 0.95 {
            s.vfo_hz = s.center_hz + (s.vfo_hz - s.center_hz).clamp(-half * 0.95, half * 0.95);
        }
    }
}

/// Puts the VFO in the middle of what the radio captures, and of the view.
pub fn centre(s: &mut Settings) {
    s.center_hz = s.vfo_hz;
    if s.view.is_some() {
        let (_, width) = view(s);
        set_view(s, s.vfo_hz - width / 2.0, width);
    }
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

/// Tunes to a bookmark: its mode, bandwidth and frequency.
pub fn apply_bookmark(s: &mut Settings, b: &Bookmark) {
    s.mode = b.mode;
    let (lo, hi) = s.mode.bandwidth_range();
    s.bandwidth_hz = b.bandwidth_hz.clamp(lo, hi);
    tune(s, b.frequency_hz);
}

/// Shows a band (or sub-band): the radio retunes if it does not cover it, the view zooms to it,
/// and the VFO moves to its middle (in the band's mode) unless it is already inside.
pub fn go_to_band(s: &mut Settings, lo: f64, hi: f64, mode: Option<Mode>) {
    let full = span(s);
    let mid = (lo + hi) / 2.0;
    let width = (hi - lo) * 1.08;
    if width >= full * 0.999 {
        s.center_hz = mid;
        s.view = None;
    } else {
        if lo < s.center_hz - full / 2.0 || hi > s.center_hz + full / 2.0 {
            s.center_hz = mid;
        }
        set_view(s, mid - width / 2.0, width);
    }
    if !(lo..hi).contains(&s.vfo_hz) {
        if let Some(m) = mode
            && m != s.mode
        {
            s.mode = m;
            s.bandwidth_hz = m.default_bandwidth();
        }
        let step = s.step_hz.max(1.0);
        tune(s, (mid / step).round() * step);
    }
}

/// Hours, minutes and seconds (UTC) of a Unix time.
pub fn utc(t: f64) -> (u32, u32, u32) {
    let d = t.rem_euclid(86_400.0) as u32;
    (d / 3600, d / 60 % 60, d % 60)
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
pub fn show(ui: &Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, radio: &Radio, ov: &mut Overlays, changed: &mut bool) -> DisplayOut {
    let id = Id::unique("display");
    super::controls::well(skin, rect, 6.0, 7.0);
    let inner = rect.shrink(5.0);
    let axis_h = 18.0;
    let spec_h = ((inner.height() - axis_h) * s.split as f32).round();
    let spec = Rect::from_min_size(inner.min, vec2(inner.width(), spec_h));
    let axis = Rect::from_min_size(pos2(inner.left(), spec.bottom()), vec2(inner.width(), axis_h));
    let wf = Rect::from_min_max(pos2(inner.left(), axis.bottom()), inner.max);

    // The view as shown: a zoom eases towards the settings' view (below); pointing and dragging act
    // on what is on screen.
    let anim_key = id.with("shown view");
    let (vstart, vspan) = ui.data(|d| d.get_temp::<(f64, f64)>(anim_key)).unwrap_or_else(|| view(s));
    let x_of = |hz: f64, vstart: f64, vspan: f64| inner.left() + ((hz - vstart) / vspan) as f32 * inner.width();
    let hz_at = |x: f32, vstart: f64, vspan: f64| vstart + ((x - inner.left()) / inner.width()) as f64 * vspan;
    let mut moved = false;
    let strip = s.show_bands.then(|| Rect::from_min_max(pos2(spec.left(), spec.bottom() - STRIP_H), spec.max));
    let region = s.region();

    // MARK: Input
    let response = ui.interact(inner, id, Sense::click_and_drag());
    let pointer = response.hover_pos().filter(|p| !ov.covered.iter().any(|c| c.contains(*p)));
    // The band (or sub-band) under a point of the strip.
    let band_under = |p: Pos2, vstart: f64, vspan: f64| -> Option<(Band, Option<Band>)> {
        if !strip.is_some_and(|r| r.contains(p)) {
            return None;
        }
        let hz = hz_at(p.x, vstart, vspan);
        let band = ov.plan.band_at(region, hz)?;
        let px_per_hz = inner.width() as f64 / vspan;
        let subs: Vec<&Band> = ov.plan.subs_of(region, band).collect();
        let sub = (!subs.is_empty() && subs.iter().all(|b| (b.end - b.start) as f64 * px_per_hz >= SUB_MIN_PX))
            .then(|| subs.into_iter().find(|b| b.contains(hz)).cloned())
            .flatten();
        Some((band.clone(), sub))
    };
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
                pan(s, -(dx / inner.width()) as f64 * vspan, vstart, vspan);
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
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
        && !axis.contains(p)
    {
        if let Some((band, sub)) = band_under(p, vstart, vspan) {
            let b = sub.as_ref().unwrap_or(&band);
            go_to_band(s, b.start_hz(), b.end_hz(), b.mode.or(band.mode));
        } else {
            let hz = hz_at(p.x, vstart, vspan);
            let step = s.step_hz.max(1.0);
            tune(s, (hz / step).round() * step);
        }
        *changed = true;
    }
    if response.double_clicked() {
        s.view = None;
        moved = true;
        *changed = true;
    }
    // A mouse wheel tunes (with Ctrl or Shift, zooms). Two fingers on a trackpad zoom (up and down)
    // and pan (sideways), unless that is turned off on the DISPLAY tab.
    let (tune_notches, zoom_notches) = match pointer {
        None => (0.0, 0.0),
        Some(_) if s.trackpad_zoom => super::controls::wheel_split_lines(ui, id, inner),
        Some(_) => super::controls::wheel_split(ui, id, inner),
    };
    if s.trackpad_zoom
        && let Some(p) = pointer
    {
        let d = super::controls::trackpad(ui, inner);
        // One axis per gesture: the one it started along, until the fingers rest a moment.
        let lock_key = id.with("swipe axis");
        let now = ui.input(|i| i.time);
        let mut lock: Option<(bool, f64)> = ui.data(|m| m.get_temp(lock_key));
        if lock.is_some_and(|(_, t)| now - t > 0.2) {
            lock = None;
        }
        if d != egui::Vec2::ZERO {
            // A clear move along the other axis takes over at once.
            let strongly = |a: f32, b: f32| a.abs() > 3.0 && a.abs() > 3.0 * b.abs();
            let vertical = match lock.map(|(v, _)| v) {
                Some(true) if strongly(d.x, d.y) => false,
                Some(false) if strongly(d.y, d.x) => true,
                Some(v) => v,
                None => d.y.abs() >= d.x.abs(),
            };
            ui.data_mut(|m| m.insert_temp(lock_key, (vertical, now)));
            if vertical {
                let dy = if s.trackpad_invert { -d.y } else { d.y } as f64;
                zoom(s, (-dy * 0.006).exp(), hz_at(p.x, vstart, vspan));
            } else {
                pan(s, -(d.x / inner.width()) as f64 * vspan, vstart, vspan);
            }
            moved = true;
            *changed = true;
        }
    }
    if zoom_notches != 0.0 {
        let around = pointer.map(|p| hz_at(p.x, vstart, vspan)).unwrap_or(s.vfo_hz);
        zoom(s, 0.8f64.powf(zoom_notches as f64), around);
        moved = true;
        *changed = true;
    }
    if tune_notches != 0.0 {
        let step = s.step_hz.max(1.0);
        tune(s, ((s.vfo_hz / step).round() + tune_notches.round() as f64) * step);
        *changed = true;
    }
    // Cursor shapes: resize on the passband edges and the split, a cross elsewhere.
    if let Some(p) = pointer {
        let icon = if axis.contains(p) {
            egui::CursorIcon::ResizeVertical
        } else if band_under(p, vstart, vspan).is_some() {
            egui::CursorIcon::PointingHand
        } else if edge_hit(p, vstart, vspan, s.vfo_hz).is_some() {
            egui::CursorIcon::ResizeHorizontal
        } else if response.dragged() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Crosshair
        };
        ui.ctx().set_cursor_icon(icon);
    }

    // MARK: The zoom, easing into place
    // A new span (a zoom) eases there; a pan or a retune at the same span follows at once.
    let (ts, tw) = view(s);
    let (vstart, vspan) = if (vspan - tw).abs() <= tw * 1e-9 {
        (ts, tw)
    } else {
        let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1) as f64;
        let k = 1.0 - (-dt / ZOOM_EASE_S).exp();
        let lo = vstart + (ts - vstart) * k;
        let hi = (vstart + vspan) + (ts + tw - vstart - vspan) * k;
        let px_hz = tw / inner.width() as f64;
        moved = true;
        if (lo - ts).abs().max((hi - ts - tw).abs()) < px_hz * 0.5 { (ts, tw) } else { (lo, hi - lo) }
    };
    ui.data_mut(|d| d.insert_temp(anim_key, (vstart, vspan)));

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

    // The band plan strip, and faint band edges up the spectrum.
    if let Some(strip) = strip {
        draw_band_strip(&painter, skin, ov.plan, region, strip, spec, vstart, vspan);
    }
    // The decoder's box, and what it found.
    if let Some(mode) = s.decoder {
        draw_decoder(
            &painter,
            skin,
            radio,
            s,
            mode,
            ov.row_times,
            spec,
            wf,
            strip.map(|r| r.top()).unwrap_or(spec.bottom()),
            vstart,
            vspan,
        );
    }
    // UTC time marks down the left of the waterfall.
    if s.show_times {
        draw_time_marks(&painter, skin, wf, ov.row_times);
    }
    // Bookmark flags.
    if s.show_bookmarks {
        let top = spec.top() + 22.0;
        let bottom = strip.map(|r| r.top()).unwrap_or(spec.bottom());
        if let Some(b) = bookmark_flags(ui, skin, &painter, id, ov.bookmarks, top, bottom, spec, vstart, vspan) {
            apply_bookmark(s, &b);
            *changed = true;
        }
    }

    // Overlay switches, top right.
    let mut x = spec.right() - 8.0;
    let pills: [(&str, &mut bool, &str); 3] = [
        ("UTC", &mut s.show_times, "time marks down the waterfall (T)"),
        ("FLAGS", &mut s.show_bookmarks, "bookmark flags"),
        ("BANDS", &mut s.show_bands, "the band plan (L)"),
    ];
    for (label, on, tip) in pills {
        if pill(ui, skin, &painter, id.with(label), &mut x, spec.top() + 5.0, label, *on).on_hover_text(tip).clicked() {
            *on = !*on;
            *changed = true;
        }
    }
    if s.view.is_some() {
        let full = span(s);
        painter.text(
            pos2(x - 6.0, spec.top() + 6.0),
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
    // Recording and playback, top left.
    draw_badges(
        &painter,
        skin,
        radio,
        s,
        ov.scan.as_ref(),
        pos2(spec.left() + if radio.overloaded() { 132.0 } else { 44.0 }, spec.top() + 6.0),
    );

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
        if let Some((band, sub)) = band_under(p, vstart, vspan) {
            let b = sub.as_ref().unwrap_or(&band);
            let name = match &sub {
                Some(sub) => format!("{} {}", band.name, sub.name),
                None => band.name.clone(),
            };
            let mode = b.mode.or(band.mode).map(|m| format!("  {}", m.label())).unwrap_or_default();
            text = format!("{name}   {}{mode}   click to go there", freq::range(b.start_hz(), b.end_hz()));
        } else if spec.contains(p) {
            let db = spec_top - (p.y - spec.top()) / spec.height() * (spec_top - spec_bottom);
            text.push_str(&format!("   {db:.1} dB"));
        } else if wf.contains(p) {
            let age = ((p.y - wf.top()) * skin.ppp) as usize;
            let n = ov.row_times.len();
            if age < n {
                let t = ov.row_times[n - 1 - age];
                let (h, m, sec) = utc(t);
                let ago = ov.row_times[n - 1] - t;
                text.push_str(&format!("   {h:02}:{m:02}:{sec:02} UTC   −{ago:.1} s"));
            } else {
                let secs = age as f32 / s.rows_per_sec.max(1.0) as f32;
                text.push_str(&format!("   −{secs:.1} s"));
            }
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

/// Sub-bands show once each is at least this wide, pixels.
const SUB_MIN_PX: f64 = 44.0;

#[allow(clippy::too_many_arguments)]
fn draw_band_strip(painter: &egui::Painter, skin: &Skin, plan: &BandPlan, region: u8, strip: Rect, spec: Rect, vstart: f64, vspan: f64) {
    let x_of = |hz: f64| strip.left() + ((hz - vstart) / vspan) as f32 * strip.width();
    let font = egui::FontId::new(9.0, egui::FontFamily::Name("label".into()));
    let px_per_hz = strip.width() as f64 / vspan;
    painter.rect_filled(strip, CornerRadius::ZERO, c32a(skin.pal.display_bottom, 0.55));
    for band in plan.bands_in(region, vstart, vstart + vspan) {
        let col = band.rgb();
        let (x0, x1) = (x_of(band.start_hz()), x_of(band.end_hz()));
        // The band's edges, faintly, up the spectrum.
        for x in [x0, x1] {
            if x > spec.left() + 1.0 && x < spec.right() - 1.0 {
                let x = x.round() + 0.5;
                painter.line_segment([pos2(x, spec.top()), pos2(x, strip.top())], Stroke::new(1.0, c32a(col, 0.16)));
            }
        }
        let subs: Vec<&Band> = plan.subs_of(region, band).collect();
        let show_subs = !subs.is_empty() && subs.iter().all(|b| (b.end - b.start) as f64 * px_per_hz >= SUB_MIN_PX);
        let segments: Vec<(f64, f64, String)> = if show_subs {
            subs.iter().map(|b| (b.start_hz(), b.end_hz(), format!("{} {}", band.name, b.name))).collect()
        } else {
            vec![(band.start_hz(), band.end_hz(), band.name.clone())]
        };
        for (k, (lo, hi, label)) in segments.into_iter().enumerate() {
            let sx0 = x_of(lo).max(strip.left());
            let sx1 = x_of(hi).min(strip.right());
            if sx1 - sx0 < 1.0 {
                continue;
            }
            let r = Rect::from_x_y_ranges(sx0..=sx1, strip.y_range());
            painter.rect_filled(r, CornerRadius::ZERO, c32a(col, if k % 2 == 0 { 0.20 } else { 0.13 }));
            painter.line_segment([pos2(sx0, r.top() + 0.5), pos2(sx1, r.top() + 0.5)], Stroke::new(1.5, c32a(col, 0.85)));
            if k > 0 {
                painter.line_segment([pos2(sx0, r.top()), pos2(sx0, r.bottom())], Stroke::new(1.0, c32a(col, 0.5)));
            }
            let text = c32(crate::theme::mix(col, [1.0; 3], 0.45));
            let galley = painter.layout_no_wrap(label, font.clone(), text);
            if galley.size().x + 8.0 <= r.width() {
                let pos = pos2(r.center().x - galley.size().x / 2.0, r.center().y - galley.size().y / 2.0 + 0.5);
                painter.galley(pos, galley, text);
            }
        }
    }
}

fn draw_time_marks(painter: &egui::Painter, skin: &Skin, wf: Rect, times: &VecDeque<f64>) {
    let n = times.len();
    if n < 3 {
        return;
    }
    let ppp = skin.ppp;
    let visible = ((wf.height() * ppp) as usize).min(n - 1);
    // Marks at least ~50 points apart, at round times.
    let k = visible.clamp(1, 300);
    let secs = (times[n - 1] - times[n - 1 - k]).max(1e-3);
    let points_per_s = k as f64 / secs / ppp as f64;
    let interval = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0]
        .into_iter()
        .find(|t| t * points_per_s >= 50.0)
        .unwrap_or(3600.0);
    let font = egui::FontId::monospace(9.5);
    let mut last_y = f32::MIN;
    for age in 0..visible {
        let (newer, older) = (times[n - 1 - age], times[n - 2 - age]);
        let mark = (newer / interval).floor();
        if mark == (older / interval).floor() {
            continue;
        }
        let y = wf.top() + (age as f32 + 0.5) / ppp;
        if y - last_y < 30.0 || y > wf.bottom() - 6.0 {
            continue;
        }
        last_y = y;
        let (h, m, sec) = utc(mark * interval);
        let label = if interval >= 60.0 { format!("{h:02}:{m:02}") } else { format!("{h:02}:{m:02}:{sec:02}") };
        let y = y.round() + 0.5;
        painter.line_segment([pos2(wf.left(), y), pos2(wf.right(), y)], Stroke::new(1.0, c32a(skin.pal.display_text, 0.06)));
        painter.line_segment([pos2(wf.left(), y), pos2(wf.left() + 9.0, y)], Stroke::new(1.0, c32a(skin.pal.display_text, 0.7)));
        let galley = painter.layout_no_wrap(label, font.clone(), c32a(skin.pal.display_text, 0.85));
        let pos = pos2(wf.left() + 12.0, y - galley.size().y / 2.0);
        painter.rect_filled(
            Rect::from_min_size(pos, galley.size()).expand2(vec2(3.0, 1.0)),
            CornerRadius::same(2),
            c32a(skin.pal.display_bottom, 0.6),
        );
        painter.galley(pos, galley, c32(skin.pal.display_text));
    }
}

/// Draws the bookmarks in view as flags on poles; returns the one clicked.
#[allow(clippy::too_many_arguments)]
fn bookmark_flags(
    ui: &Ui,
    skin: &Skin,
    painter: &egui::Painter,
    id: Id,
    bookmarks: &Bookmarks,
    top: f32,
    bottom: f32,
    spec: Rect,
    vstart: f64,
    vspan: f64,
) -> Option<Bookmark> {
    let x_of = |hz: f64| spec.left() + ((hz - vstart) / vspan) as f32 * spec.width();
    let font = egui::FontId::new(9.0, egui::FontFamily::Name("label".into()));
    let mut shown: Vec<(f32, &Bookmark)> = bookmarks
        .list
        .iter()
        .filter(|b| b.frequency_hz >= vstart && b.frequency_hz <= vstart + vspan)
        .map(|b| (x_of(b.frequency_hz), b))
        .collect();
    shown.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Three rows of flags; one that fits in none shows as a pole only.
    const ROWS: usize = 3;
    let mut row_end = [f32::MIN; ROWS];
    let mut clicked = None;
    let mut hovered: Option<(Rect, &Bookmark)> = None;
    for (x, b) in shown {
        let col = b.rgb();
        let x = x.round() + 0.5;
        let galley = painter.layout_no_wrap(b.name.clone(), font.clone(), c32(skin.pal.bg));
        let w = galley.size().x + 10.0;
        // Flags fly to the right of their pole, or to the left near the right edge.
        let left = if x + w > spec.right() - 2.0 { x - w } else { x };
        let row = (0..ROWS).find(|&r| row_end[r] < left - 3.0);
        let y = top + row.unwrap_or(0) as f32 * 16.0;
        painter.line_segment([pos2(x, if row.is_some() { y } else { top }), pos2(x, bottom)], Stroke::new(1.0, c32a(col, 0.3)));
        let Some(row) = row else { continue };
        row_end[row] = left + w;
        let flag = Rect::from_min_size(pos2(left, y), vec2(w, 14.0));
        let resp = ui.interact(flag, id.with(("bookmark", &b.id)), Sense::click());
        let a = if resp.hovered() { 1.0 } else { 0.82 };
        painter.rect_filled(flag, CornerRadius::same(3), c32a(col, a));
        painter.galley(pos2(flag.left() + 5.0, flag.center().y - galley.size().y / 2.0 + 0.5), galley, c32(skin.pal.bg));
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            hovered = Some((flag, b));
        }
        if resp.clicked() {
            clicked = Some(b.clone());
        }
    }
    // What a hovered flag is.
    if let Some((flag, b)) = hovered {
        let mut lines =
            vec![b.name.clone(), format!("{:.4} MHz  {}  {}", b.frequency_hz / 1e6, b.mode.label(), freq::span(b.bandwidth_hz))];
        if let Some(g) = &b.group {
            lines.push(format!("group: {g}"));
        }
        if let Some(n) = b.notes.as_deref().filter(|n| !n.is_empty()) {
            lines.push(n.chars().take(80).collect());
        }
        lines.push("click to tune · K for the list".into());
        let font = egui::FontId::monospace(10.0);
        let w = lines.iter().map(|l| painter.layout_no_wrap(l.clone(), font.clone(), egui::Color32::WHITE).size().x).fold(0.0, f32::max);
        let mut r = Rect::from_min_size(pos2(flag.left(), flag.bottom() + 4.0), vec2(w + 14.0, lines.len() as f32 * 14.0 + 8.0));
        if r.right() > spec.right() - 4.0 {
            r = r.translate(vec2(spec.right() - 4.0 - r.right(), 0.0));
        }
        painter.rect_filled(r, CornerRadius::same(4), c32a(skin.pal.display_bottom, 0.95));
        painter.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, c32a(b.rgb(), 0.7)), egui::StrokeKind::Inside);
        for (i, l) in lines.iter().enumerate() {
            let c = if i == 0 { c32(b.rgb()) } else { c32a(skin.pal.display_text, 0.85) };
            painter.text(r.min + vec2(7.0, 4.0 + i as f32 * 14.0), Align2::LEFT_TOP, l, font.clone(), c);
        }
    }
    clicked
}

/// A small switch drawn in the display glass, right-aligned at `x` (which moves left past it).
#[allow(clippy::too_many_arguments)]
fn pill(ui: &Ui, skin: &Skin, painter: &egui::Painter, id: Id, x: &mut f32, y: f32, label: &str, on: bool) -> egui::Response {
    let font = egui::FontId::new(8.5, egui::FontFamily::Name("label".into()));
    let pal = &skin.pal;
    let galley = painter.layout_no_wrap(label.to_string(), font, c32(pal.bg));
    let r = Rect::from_min_size(pos2(*x - galley.size().x - 12.0, y), vec2(galley.size().x + 12.0, 14.0));
    *x = r.left() - 5.0;
    let resp = ui.interact(r, id, Sense::click());
    let hover = resp.hovered();
    if on {
        painter.rect_filled(r, CornerRadius::same(7), c32a(pal.accent, if hover { 0.95 } else { 0.78 }));
    } else {
        painter.rect_filled(r, CornerRadius::same(7), c32a(pal.display_bottom, 0.7));
        painter.rect_stroke(
            r,
            CornerRadius::same(7),
            Stroke::new(1.0, c32a(pal.accent, if hover { 0.8 } else { 0.4 })),
            egui::StrokeKind::Inside,
        );
    }
    let color = if on { c32(pal.bg) } else { c32a(pal.display_text, 0.75) };
    painter.galley_with_override_text_color(
        pos2(r.center().x - galley.size().x / 2.0, r.center().y - galley.size().y / 2.0 + 0.5),
        galley,
        color,
    );
    if hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Small badges for what is being recorded or played.
fn draw_badges(painter: &egui::Painter, skin: &Skin, radio: &Radio, s: &Settings, scan: Option<&(String, bool)>, at: Pos2) {
    use super::recordings::{clock, size};
    let pal = &skin.pal;
    let font = egui::FontId::new(9.5, egui::FontFamily::Name("label".into()));
    let mut x = at.x;
    let mut badge = |text: String, colour: [f32; 3], filled: bool| {
        let galley = painter.layout_no_wrap(text, font.clone(), if filled { c32([1.0; 3]) } else { c32(colour) });
        let r = Rect::from_min_size(pos2(x, at.y), vec2(galley.size().x + 14.0, 18.0));
        if filled {
            painter.rect_filled(r, CornerRadius::same(4), c32a(colour, 0.9));
        } else {
            painter.rect_filled(r, CornerRadius::same(4), c32a(pal.display_bottom, 0.8));
            painter.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, c32a(colour, 0.8)), egui::StrokeKind::Inside);
        }
        painter.galley(pos2(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, c32([1.0; 3]));
        x = r.right() + 6.0;
    };
    let audio = radio.listener.audio_rec.status();
    if audio.recording {
        let kind = if audio.auto { "AUTO" } else { "REC" };
        badge(format!("● {kind}  {}  {}", clock(audio.seconds), size(audio.bytes)), pal.red, true);
    } else if s.auto_record && s.squelch_on {
        badge("AUTO ARMED".into(), pal.red, false);
    }
    let iq = radio.listener.iq_rec.status();
    if iq.recording {
        badge(format!("● IQ  {}  {}", clock(iq.seconds), size(iq.bytes)), pal.red, true);
    }
    if let Some((text, signal)) = scan {
        badge(text.clone(), if *signal { pal.green } else { pal.accent }, *signal);
    }
    if radio.playback.is_some() {
        badge("▶ PLAYING A FILE".into(), pal.yellow, false);
    }
    if radio.player.is_some() {
        badge("▶ PLAYING A RECORDING (RADIO HELD)".into(), pal.yellow, false);
    }
}

/// The decoder's box (300–3300 Hz above its dial) on the display; FT8 and WSPR messages beside their
/// signals on the waterfall, at the end of their transmissions; CW and PSK31 signals marked on the
/// spectrum with their newest text.
#[allow(clippy::too_many_arguments)]
fn draw_decoder(
    painter: &egui::Painter,
    skin: &Skin,
    radio: &Radio,
    s: &Settings,
    mode: sf_modem::ModeId,
    times: &VecDeque<f64>,
    spec: Rect,
    wf: Rect,
    spec_bottom: f32,
    vstart: f64,
    vspan: f64,
) {
    let pal = &skin.pal;
    let x_of = |hz: f64| spec.left() + ((hz - vstart) / vspan) as f32 * spec.width();
    let dial = s.decoder_dial();
    let (x0, x1) = (x_of(dial + 300.0), x_of(dial + 3_300.0));
    if x1 < spec.left() || x0 > spec.right() {
        return;
    }
    let colour = pal.yellow;
    let bx = Rect::from_x_y_ranges(x0.max(spec.left())..=x1.min(spec.right()), spec.top()..=spec_bottom);
    painter.rect_filled(bx, CornerRadius::ZERO, c32a(colour, 0.05));
    for x in [x0, x1] {
        if x >= spec.left() && x <= spec.right() {
            painter.line_segment([pos2(x, spec.top()), pos2(x, wf.bottom())], Stroke::new(1.0, c32a(colour, 0.35)));
        }
    }
    let font = egui::FontId::new(8.5, egui::FontFamily::Name("label".into()));
    painter.text(pos2(bx.left() + 3.0, spec_bottom - 3.0), Align2::LEFT_BOTTOM, mode.label(), font, c32a(colour, 0.9));
    // Too narrow on screen to label anything legibly.
    if x1 - x0 < 140.0 {
        return;
    }
    let view = radio.modem.view.lock().unwrap();
    let mono = egui::FontId::monospace(9.5);
    let mut taken: Vec<Rect> = Vec::new();
    let mut place = |r: Rect| -> Option<Rect> {
        let mut r = r;
        for _ in 0..6 {
            if !taken.iter().any(|t| t.intersects(r)) {
                taken.push(r);
                return Some(r);
            }
            r = r.translate(vec2(0.0, r.height() + 1.0));
        }
        None
    };
    if mode.is_slot_mode() {
        // Each transmission ends 13.14 s (FT8) or 111.6 s (WSPR) into its slot; the label sits there.
        let (end, centre) = if mode == sf_modem::ModeId::Ft8 { (0.5 + 12.64, 3.5 * 6.25) } else { (1.0 + 110.6, 0.0) };
        let n = times.len();
        for h in view.heard.iter().rev().filter(|h| h.decode.mode == mode).take(150) {
            let t = h.decode.slot_start + end + h.decode.time_offset;
            let idx = times.partition_point(|x| *x <= t);
            if idx == 0 || idx >= n {
                continue;
            }
            let y = wf.top() + (n - idx) as f32 / skin.ppp;
            if y > wf.bottom() - 10.0 {
                continue;
            }
            let x = x_of(h.dial_hz + h.decode.frequency_hz + centre);
            if x < spec.left() || x > spec.right() - 20.0 {
                continue;
            }
            let cq = h.decode.message.starts_with("CQ ");
            let c = if cq { pal.green } else { pal.display_text };
            let galley = painter.layout_no_wrap(h.decode.message.clone(), mono.clone(), c32(c));
            let Some(r) = place(Rect::from_min_size(pos2(x + 3.0, y - galley.size().y), galley.size()).expand2(vec2(2.0, 0.5))) else {
                continue;
            };
            painter.rect_filled(r, CornerRadius::same(2), c32a(pal.display_bottom, 0.72));
            painter.line_segment([pos2(x, r.center().y - 3.0), pos2(x, r.center().y + 3.0)], Stroke::new(1.5, c32a(c, 0.9)));
            painter.galley(r.min + vec2(2.0, 0.5), galley, c32(c));
        }
    } else {
        // Followed signals: a tick at the bottom of the spectrum, the newest text beside it.
        for &(id, rf, _snr, decoding) in &view.tracks {
            let x = x_of(rf);
            if x < spec.left() || x > spec.right() {
                continue;
            }
            let c = if decoding { pal.yellow } else { pal.display_text };
            painter.line_segment(
                [pos2(x, spec_bottom - 10.0), pos2(x, spec_bottom)],
                Stroke::new(2.0, c32a(c, if decoding { 0.9 } else { 0.4 })),
            );
            let Some(st) = view.streams.iter().find(|st| st.track == id) else { continue };
            let tail: String = st.text.replace('\n', " ").chars().rev().take(26).collect::<Vec<_>>().into_iter().rev().collect();
            let tail = tail.trim().to_string();
            if tail.is_empty() {
                continue;
            }
            let galley = painter.layout_no_wrap(tail, mono.clone(), c32(pal.display_text));
            let Some(r) =
                place(Rect::from_min_size(pos2(x + 3.0, spec_bottom - 24.0 - galley.size().y), galley.size()).expand2(vec2(2.0, 0.5)))
            else {
                continue;
            };
            painter.rect_filled(r, CornerRadius::same(2), c32a(pal.display_bottom, 0.75));
            painter.galley(r.min + vec2(2.0, 0.5), galley, c32(pal.display_text));
        }
    }
}
