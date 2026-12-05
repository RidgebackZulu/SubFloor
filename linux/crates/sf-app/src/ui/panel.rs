//! The faceplate: the top panel (power, frequency display, modes, S-meter, bandwidth, step and
//! the tuning dial) and the side panel (the RSP's front end, sampling, display).

use super::controls::{self, ButtonStyle, KnobSpec, button, fader, knob, lamp, section, selector};
use super::display::{self, span, tune, view};
use super::{Skin, c32, c32a, freq, rgba};
use crate::radio::Radio;
use crate::settings::{Agc, Mode, RxAgc, Settings, Source};
use egui::{Align2, Id, Rect, Sense, Ui, pos2, vec2};
use sf_dsp::analyzer::FFT_SIZES;
use sf_dsp::rsp;
use sf_dsp::window::WindowKind;
use sf_gfx::colormap::Colormap;
use sf_gfx::widgets::{Kind, Widget};
use sf_sdrplay::RspState;

pub const TOP_H: f32 = 172.0;
pub const SIDE_W: f32 = 384.0;
pub const STATUS_H: f32 = 24.0;

/// Draws the brushed faceplate for a panel, with its screws.
pub fn faceplate(skin: &mut Skin, rect: Rect, seed: u32) {
    skin.push(
        Widget::new(Kind::Panel, skin.px(rect)).p([0.0, 0.0, 0.0, 0.0]).c1(rgba(skin.pal.face, 1.0)).c2([1.0, 0.8, 0.0, 0.0]).seed(seed),
    );
    controls::screws(skin, rect, 9.0, seed);
}

// MARK: The top panel

pub fn top(ui: &mut Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, radio: &Radio, changed: &mut bool) {
    faceplate(skin, rect, 11);
    let x0 = rect.left();
    let y0 = rect.top();

    // Power and the source lamps.
    let power = Rect::from_min_size(pos2(x0 + 24.0, y0 + 30.0), vec2(74.0, 40.0));
    skin.silk(ui.painter(), pos2(power.center().x, y0 + 14.0), Align2::CENTER_TOP, "POWER", 9.5, skin.face_text());
    if button(ui, skin, Id::unique("power"), power, if s.running { "ON" } else { "OFF" }, s.running, ButtonStyle::Lit).clicked() {
        s.running = !s.running;
        *changed = true;
    }
    // The source: the RSP (with the demo band standing in while it is unavailable) or the demo.
    let sources = [("RSP", Source::Rsp), ("DEMO", Source::Demo)];
    for (i, (name, src)) in sources.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(x0 + 16.0 + i as f32 * 46.0, y0 + 84.0), vec2(42.0, 24.0));
        if button(ui, skin, Id::unique(("source", name)), r, name, s.source == src, ButtonStyle::Led).clicked() && s.source != src {
            s.source = src;
            *changed = true;
        }
    }
    let (state_text, state_col, state_on) = source_state(skin, s, radio);
    let lc = pos2(x0 + 22.0, y0 + 124.0);
    lamp(skin, lc, 4.5, state_on, state_col);
    skin.silk(ui.painter(), lc + vec2(10.0, 0.0), Align2::LEFT_CENTER, &state_text, 8.0, skin.face_text());
    let oc = pos2(x0 + 22.0, y0 + 144.0);
    lamp(skin, oc, 4.5, if radio.overloaded() { 1.0 } else { 0.0 }, skin.pal.red);
    skin.silk(ui.painter(), oc + vec2(10.0, 0.0), Align2::LEFT_CENTER, "OVERLOAD", 8.0, skin.dim());

    // The frequency display.
    let vfd = Rect::from_min_size(pos2(x0 + 124.0, y0 + 16.0), vec2(474.0, 92.0));
    vfd_display(ui, skin, vfd, s, changed);

    // The mode keys.
    let mut x = vfd.left();
    for m in Mode::ALL {
        let r = Rect::from_min_size(pos2(x, vfd.bottom() + 14.0), vec2(62.0, 34.0));
        if button(ui, skin, Id::unique(("mode", m.label())), r, m.label(), s.mode == m, ButtonStyle::Led).clicked() && s.mode != m {
            s.mode = m;
            s.bandwidth_hz = m.default_bandwidth();
            *changed = true;
        }
        x += (vfd.width() - 62.0) / (Mode::ALL.len() - 1) as f32;
    }

    // The S-meter.
    let meter = Rect::from_min_size(pos2(vfd.right() + 18.0, y0 + 16.0), vec2(268.0, 140.0));
    s_meter(ui, skin, meter, s, radio);

    // Bandwidth and tuning step, centred between the meter and the dial.
    let dial_d = (rect.height() - 26.0).min(150.0);
    let dial_left = rect.right() - dial_d - 28.0;
    let cluster_w = 96.0 + 6.0 + 150.0;
    let cx = (meter.right() + dial_left) * 0.5 - cluster_w * 0.5;
    let bw_cell = Rect::from_min_size(pos2(cx.max(meter.right() + 14.0), y0 + 14.0), vec2(96.0, 120.0));
    let (lo, hi) = s.mode.bandwidth_range();
    let mut bw = s.bandwidth_hz;
    let spec = KnobSpec { min: lo, max: hi, default: s.mode.default_bandwidth(), log: true, step: 10.0, bipolar: false };
    if knob(ui, skin, Id::unique("bw"), bw_cell, &mut bw, spec, "BANDWIDTH", freq::span).changed() {
        s.bandwidth_hz = bw;
        *changed = true;
    }
    const STEPS: [(f64, &str); 9] =
        [(1.0, "1"), (10.0, "10"), (100.0, "100"), (500.0, "500"), (1e3, "1K"), (5e3, "5K"), (9e3, "9K"), (10e3, "10K"), (100e3, "100K")];
    let step_cell = Rect::from_min_size(pos2(bw_cell.right() + 6.0, y0 + 14.0), vec2(150.0, 140.0));
    let mut si = STEPS.iter().position(|(v, _)| (*v - s.step_hz).abs() < 0.5).unwrap_or(2);
    let labels: Vec<&str> = STEPS.iter().map(|(_, l)| *l).collect();
    if selector(ui, skin, Id::unique("step"), step_cell, &mut si, &labels, "STEP Hz").changed() {
        s.step_hz = STEPS[si].0;
        *changed = true;
    }

    // The tuning dial, at the right.
    let dial = Rect::from_center_size(pos2(rect.right() - dial_d * 0.5 - 28.0, rect.center().y + 2.0), vec2(dial_d, dial_d));
    if dial.left() > step_cell.right() + 4.0 {
        tuning_dial(ui, skin, dial, s, changed);
    }
}

/// The source lamp: what is feeding the display, and how the RSP is doing.
fn source_state(skin: &Skin, s: &Settings, radio: &Radio) -> (String, [f32; 3], f32) {
    let on = if s.running { 1.0 } else { 0.25 };
    if radio.playback.is_some() {
        return ("PLAYING A FILE".into(), skin.pal.yellow, on);
    }
    match (&s.source, &radio.rsp_status) {
        (Source::Demo, _) => ("DEMO BAND".into(), skin.pal.yellow, on),
        (Source::Rsp, Some(st)) => match &st.state {
            RspState::Streaming | RspState::Idle => {
                let name = st.info.as_ref().map(|i| i.model.name().to_uppercase()).unwrap_or_else(|| "RSP".into());
                (name, skin.pal.green, on)
            }
            RspState::Connecting => ("CONNECTING".into(), skin.pal.yellow, 0.6),
            RspState::Unavailable { .. } => ("NO RSP · DEMO".into(), skin.pal.red, 1.0),
        },
        (Source::Rsp, None) => ("CONNECTING".into(), skin.pal.yellow, 0.6),
    }
}

/// The seven-segment frequency display. Turn a digit with the wheel or drag it up and down; click
/// to type a frequency (`14.074`, `7074k`, `+5k`…).
fn vfd_display(ui: &mut Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, changed: &mut bool) {
    controls::well(skin, rect, 7.0, 9.0);
    let id = Id::unique("vfd");
    let editing_key = id.with("edit");
    let mut editing: Option<String> = ui.data(|d| d.get_temp(editing_key));

    let digit_w = 33.0;
    let digit_h = 58.0;
    let group_gap = 11.0;
    let top = rect.top() + 14.0;
    let mut x = rect.left() + 16.0;
    let hz = s.vfo_hz.round() as u64;
    let msd = if hz == 0 { 0 } else { (hz as f64).log10().floor() as i32 };
    let vfd_col = skin.pal.vfd;
    let ghost = [vfd_col[0] * 0.35, vfd_col[1] * 0.35, vfd_col[2] * 0.35, 0.20];
    let mut digit_rects = Vec::new();
    for k in 0..10 {
        let power = 9 - k;
        let r = Rect::from_min_size(pos2(x, top), vec2(digit_w, digit_h));
        let d = (hz / 10u64.pow(power as u32)) % 10;
        // Leading zeros above the MHz digit are blank; the dots mark MHz and kHz.
        let blank = power > msd && power > 6;
        let dp = power == 6 || power == 3;
        let value = if blank { 10.0 } else { d as f32 };
        if editing.is_none() {
            skin.push(
                Widget::new(Kind::Digit, skin.px(r)).p([value, if dp { 1.0 } else { 0.0 }, 1.0, 0.11]).c0(rgba(vfd_col, 1.0)).c1(ghost),
            );
        }
        digit_rects.push((r, power));
        x += digit_w + if dp { group_gap } else { 1.0 };
    }
    let info_x = x + 14.0;
    skin.silk(ui.painter(), pos2(info_x, top + 4.0), Align2::LEFT_TOP, "MHz", 11.0, skin.pal.vfd);
    ui.painter().text(pos2(info_x, top + 26.0), Align2::LEFT_TOP, s.mode.label(), egui::FontId::monospace(13.0), c32a(skin.pal.vfd, 0.85));
    ui.painter().text(
        pos2(info_x, top + 44.0),
        Align2::LEFT_TOP,
        format!("STEP {}", freq::span(s.step_hz).replace(".0 ", " ")),
        egui::FontId::monospace(9.5),
        c32a(skin.pal.vfd, 0.6),
    );
    ui.painter().text(
        pos2(rect.left() + 16.0, rect.bottom() - 8.0),
        Align2::LEFT_BOTTOM,
        "VFO A",
        egui::FontId::monospace(9.5),
        c32a(skin.pal.vfd, 0.55),
    );
    ui.painter().text(
        pos2(rect.left() + 80.0, rect.bottom() - 8.0),
        Align2::LEFT_BOTTOM,
        format!("CTR {:.4}", s.center_hz / 1e6),
        egui::FontId::monospace(9.5),
        c32a(skin.pal.vfd, 0.45),
    );

    if let Some(text) = editing.as_mut() {
        let area = Rect::from_min_size(pos2(rect.left() + 14.0, top + 6.0), vec2(info_x - rect.left() - 24.0, digit_h - 12.0));
        let edit = egui::TextEdit::singleline(text)
            .font(egui::FontId::monospace(32.0))
            .text_color(c32(skin.pal.vfd))
            .frame(egui::Frame::NONE)
            .hint_text("14.074  7074k  +5k");
        let r = ui.put(area, edit);
        r.request_focus();
        let (enter, escape) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if enter {
            if let Some(f) = freq::parse(text, s.vfo_hz) {
                tune(s, f);
                *changed = true;
            }
            editing = None;
        } else if escape || r.lost_focus() {
            editing = None;
        }
    } else {
        for (r, power) in digit_rects {
            let rid = id.with(power);
            let resp = ui.interact(r, rid, Sense::click_and_drag());
            let unit = 10f64.powi(power);
            let mut delta = controls::wheel_notches(ui, rid, r).round() as f64;
            if resp.dragged() {
                let acc_key = rid.with("acc");
                let dy = resp.drag_delta().y;
                delta += ui.data_mut(|d| {
                    let a = d.get_temp_mut_or_default::<f32>(acc_key);
                    *a -= dy;
                    let st = (*a / 16.0).trunc();
                    *a -= st * 16.0;
                    st as f64
                });
            }
            if delta != 0.0 {
                tune(s, (s.vfo_hz + delta * unit).max(10e3));
                *changed = true;
            }
            if resp.hovered() || resp.dragged() {
                let y = r.bottom() + 3.0;
                ui.painter()
                    .line_segment([pos2(r.left() + 5.0, y), pos2(r.right() - 3.0, y)], egui::Stroke::new(2.0, c32a(skin.pal.vfd, 0.8)));
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            if resp.clicked() {
                editing = Some(String::new());
            }
        }
    }
    ui.data_mut(|d| match &editing {
        Some(t) => {
            d.insert_temp(editing_key, t.clone());
        }
        None => d.remove::<String>(editing_key),
    });
}

/// The analog S-meter, reading the power in the passband.
fn s_meter(ui: &Ui, skin: &mut Skin, rect: Rect, s: &Settings, radio: &Radio) {
    controls::well(skin, rect, 7.0, 8.0);
    let face = rect.shrink(7.0);
    let face = Rect::from_min_max(face.min, pos2(face.max.x, face.max.y - 20.0));
    // dBm from dBFS, through the front end's gain: calibrated against the RSP in M2.
    let dbm = |dbfs: f32| dbfs - 10.0 - radio.gain_db(s) as f32;
    let v_of =
        |dbm: f32| if dbm <= -73.0 { ((dbm + 121.0) / 48.0).clamp(0.0, 1.0) * 0.6 } else { 0.6 + ((dbm + 73.0) / 60.0).min(1.05) * 0.4 };
    let level = dbm(radio.level_db);
    let peak = dbm(radio.level_peak_db);
    skin.push(
        Widget::new(Kind::Meter, skin.px(face))
            .p([v_of(level), v_of(peak), 0.0, 0.0])
            .c0(rgba([0.80, 0.12, 0.12], 1.0))
            .c1(rgba(skin.pal.meter_face, 1.0))
            .c2(rgba(skin.pal.meter_ink, 1.0)),
    );
    // The scale's numbers, placed on the same arc the shader draws.
    let painter = ui.painter();
    let pivot = pos2(face.center().x, face.top() + face.height() * 1.28);
    let r = face.height() * 1.02 + 14.0;
    for (v, t, red) in [
        (0.0, "1", false),
        (0.15, "3", false),
        (0.30, "5", false),
        (0.45, "7", false),
        (0.60, "9", false),
        (0.733, "+20", true),
        (0.867, "+40", true),
        (1.0, "+60", true),
    ] {
        let a: f32 = (v - 0.5) * 1.40;
        let p = pivot + vec2(a.sin(), -a.cos()) * r;
        let col = if red { [0.75, 0.10, 0.10] } else { skin.pal.meter_ink };
        painter.text(p, Align2::CENTER_CENTER, t, egui::FontId::new(10.0, egui::FontFamily::Name("label".into())), c32(col));
    }
    painter.text(
        pos2(face.left() + 12.0, face.bottom() - 16.0),
        Align2::LEFT_BOTTOM,
        "S",
        egui::FontId::new(13.0, egui::FontFamily::Name("label".into())),
        c32(skin.pal.meter_ink),
    );
    painter.text(
        pos2(face.right() - 10.0, face.bottom() - 16.0),
        Align2::RIGHT_BOTTOM,
        "dB",
        egui::FontId::new(9.0, egui::FontFamily::Name("label".into())),
        c32(skin.pal.meter_ink),
    );
    // The digital readout under the face.
    let s_text = if level <= -73.0 {
        format!("S{}", (((level + 127.0) / 6.0).floor().clamp(0.0, 9.0)) as i32)
    } else {
        format!("S9+{:.0}", level + 73.0)
    };
    painter.text(
        pos2(rect.left() + 12.0, rect.bottom() - 8.0),
        Align2::LEFT_BOTTOM,
        format!("{s_text:<6} {level:>6.1} dBm"),
        egui::FontId::monospace(11.0),
        c32a(skin.pal.vfd, 0.9),
    );
    painter.text(
        rect.right_bottom() + vec2(-12.0, -8.0),
        Align2::RIGHT_BOTTOM,
        "PASSBAND",
        egui::FontId::monospace(9.0),
        c32a(skin.pal.vfd, 0.5),
    );
}

/// The big dial: turn it round (or use the wheel on it) to tune by the step; 50 steps a turn.
fn tuning_dial(ui: &Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, changed: &mut bool) {
    let id = Id::unique("dial");
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let center = rect.center();
    let angle_key = id.with("angle");
    let mut angle: f32 = ui.data(|d| d.get_temp(angle_key)).unwrap_or(0.0);
    let mut steps = 0.0f64;
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let prev = p - resp.drag_delta();
        let a1 = (p - center).angle();
        let a0 = (prev - center).angle();
        let mut d = a1 - a0;
        if d > std::f32::consts::PI {
            d -= std::f32::consts::TAU;
        } else if d < -std::f32::consts::PI {
            d += std::f32::consts::TAU;
        }
        if (p - center).length() > 8.0 {
            angle += d;
            let acc_key = id.with("acc");
            steps += ui.data_mut(|dd| {
                let a = dd.get_temp_mut_or_default::<f32>(acc_key);
                *a += d / (std::f32::consts::TAU / 50.0);
                let w = a.trunc();
                *a -= w;
                w as f64
            });
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    let notches = controls::wheel_notches(ui, id, rect);
    if notches != 0.0 {
        steps += notches.round() as f64;
        angle += notches * std::f32::consts::TAU / 50.0;
    }
    if steps != 0.0 {
        let step = s.step_hz.max(1.0);
        tune(s, ((s.vfo_hz / step).round() + steps) * step);
        *changed = true;
    }
    ui.data_mut(|d| d.insert_temp(angle_key, angle));
    skin.push(
        Widget::new(Kind::Knob, skin.px(rect))
            .p([angle, 1.0, 0.0, 0.0])
            .c0(rgba(skin.pal.accent, 1.0))
            .c1(rgba(skin.pal.metal, 1.0))
            .c2([0.0, 0.0, 0.0, 0.0]),
    );
    skin.silk(ui.painter(), pos2(center.x, rect.top() - 2.0), Align2::CENTER_BOTTOM, "TUNING", 9.0, skin.face_text());
}

// MARK: The side panel

/// The RADIO tab: the RSP's front end, sampling, and how the device is doing.
pub fn radio_tab(
    ui: &mut Ui,
    skin: &mut Skin,
    area: Rect,
    s: &mut Settings,
    radio: &Radio,
    links: &super::side::Links,
    changed: &mut bool,
) {
    let w = area.width();
    let x0 = area.left();
    let mut y = area.top();

    // RF front end.
    let sec = Rect::from_min_size(pos2(x0, y), vec2(w, 214.0));
    section(ui, skin, sec, "RF FRONT END");
    let cw = w / 3.0;
    let row = |i: f32, top: f32, h: f32| Rect::from_min_size(pos2(x0 + cw * i, top), vec2(cw, h));
    let model = radio.model();
    let states = model.lna_states(s.center_hz);
    let (lna_labels, lna_title): (Vec<String>, &str) = match model.lna_attenuation_db(s.center_hz) {
        Some(table) => (table.iter().map(|a| format!("{a:.0}")).collect(), "LNA ATT dB"),
        None => ((0..states).map(|i| format!("{i}")).collect(), "LNA STATE"),
    };
    let lna_refs: Vec<&str> = lna_labels.iter().map(|l| l.as_str()).collect();
    let mut lna = (s.lna_state as usize).min(states - 1);
    if selector(ui, skin, Id::unique("lna"), row(0.0, y + 12.0, 106.0), &mut lna, &lna_refs, lna_title).changed() {
        s.lna_state = lna as u32;
        *changed = true;
    }
    let mut gr = if s.agc == Agc::Off { s.if_gain_reduction } else { radio.agc_gr };
    let gr_spec = KnobSpec::linear(20.0, 59.0, 40.0, 1.0);
    let label = if s.agc == Agc::Off { "IF GAIN RED." } else { "IF GR (AGC)" };
    if knob(ui, skin, Id::unique("ifgr"), row(1.0, y + 12.0, 102.0), &mut gr, gr_spec, label, |v| format!("{v:.0} dB")).changed() {
        s.if_gain_reduction = gr;
        s.agc = Agc::Off;
        *changed = true;
    }
    let agcs = [Agc::Off, Agc::Hz5, Agc::Hz50, Agc::Hz100];
    let mut ai = agcs.iter().position(|a| *a == s.agc).unwrap_or(0);
    if selector(ui, skin, Id::unique("agc"), row(2.0, y + 12.0, 106.0), &mut ai, &["OFF", "5", "50", "100"], "HW AGC Hz").changed() {
        s.agc = agcs[ai];
        *changed = true;
    }
    let y2 = y + 118.0;
    let mut sp = s.agc_setpoint;
    if knob(ui, skin, Id::unique("setpoint"), row(0.0, y2, 90.0), &mut sp, KnobSpec::linear(-60.0, -15.0, -30.0, 1.0), "AGC SET", |v| {
        format!("{v:.0} dBFS")
    })
    .changed()
    {
        s.agc_setpoint = sp;
        *changed = true;
    }
    let mut ppm = s.ppm;
    if knob(ui, skin, Id::unique("ppm"), row(1.0, y2, 90.0), &mut ppm, KnobSpec::linear(-50.0, 50.0, 0.0, 0.1).bipolar(), "PPM", |v| {
        format!("{v:+.1}")
    })
    .changed()
    {
        s.ppm = ppm;
        *changed = true;
    }
    // The model's own switches: Bias-T, the broadcast notches, HDR, and the antenna input.
    let bx = x0 + cw * 2.0 + 10.0;
    let bw = cw - 20.0;
    let antennas = model.antennas();
    let mut toggles: Vec<(&str, bool, u8)> = Vec::new();
    if model.has_bias_t() {
        toggles.push(("BIAS-T", s.bias_t, 0));
    }
    if model.has_fm_notch() {
        toggles.push(("FM NOTCH", s.rf_notch, 1));
    }
    if model.has_dab_notch() {
        toggles.push(("DAB NOTCH", s.dab_notch, 2));
    }
    if model.has_hdr() {
        toggles.push(("HDR", s.hdr, 3));
    }
    let ant_label = antennas.get(s.antenna.min(antennas.len().saturating_sub(1))).map(|a| format!("ANT {a}"));
    if let Some(l) = &ant_label {
        toggles.push((l.as_str(), true, 4));
    }
    let n = toggles.len().max(1) as f32;
    let bh = ((88.0 - (n - 1.0) * 5.0) / n).min(25.0);
    for (i, (name, on, which)) in toggles.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(bx, y2 + 2.0 + i as f32 * (bh + 5.0)), vec2(bw, bh));
        if button(ui, skin, Id::unique(("rf", which)), r, name, on, ButtonStyle::Led).clicked() {
            match which {
                0 => s.bias_t = !s.bias_t,
                1 => s.rf_notch = !s.rf_notch,
                2 => s.dab_notch = !s.dab_notch,
                3 => s.hdr = !s.hdr,
                _ => s.antenna = (s.antenna + 1) % antennas.len().max(1),
            }
            *changed = true;
        }
    }
    y = sec.bottom() + 16.0;

    // Sampling.
    let sec = Rect::from_min_size(pos2(x0, y), vec2(w, 132.0));
    section(ui, skin, sec, "SAMPLING");
    let rates: Vec<String> = rsp::SAMPLE_RATES.iter().map(|r| format!("{}", r / 1e6)).collect();
    let rate_refs: Vec<&str> = rates.iter().map(|r| r.as_str()).collect();
    let mut ri = rsp::SAMPLE_RATES.iter().position(|r| (*r - s.sample_rate).abs() < 1.0).unwrap_or(0);
    if selector(ui, skin, Id::unique("rate"), row(0.0, y + 12.0, 106.0), &mut ri, &rate_refs, "RATE MS/s").changed() {
        s.sample_rate = rsp::SAMPLE_RATES[ri];
        s.if_bandwidth_khz = rsp::if_bandwidth_for_rate(s.sample_rate / s.decimation as f64);
        s.view = None;
        *changed = true;
    }
    let decs: Vec<String> = rsp::DECIMATIONS.iter().map(|d| format!("{d}")).collect();
    let dec_refs: Vec<&str> = decs.iter().map(|d| d.as_str()).collect();
    let mut di = rsp::DECIMATIONS.iter().position(|d| *d == s.decimation).unwrap_or(0);
    if selector(ui, skin, Id::unique("dec"), row(1.0, y + 12.0, 106.0), &mut di, &dec_refs, "DECIMATE").changed() {
        s.decimation = rsp::DECIMATIONS[di];
        s.if_bandwidth_khz = rsp::if_bandwidth_for_rate(s.sample_rate / s.decimation as f64);
        s.view = None;
        *changed = true;
    }
    let ifs: Vec<String> = rsp::IF_BANDWIDTHS_KHZ
        .iter()
        .map(|k| if *k >= 1000 { format!("{:.1}", *k as f64 / 1e3) } else { format!(".{}", k / 100) })
        .collect();
    let if_refs: Vec<&str> = ifs.iter().map(|d| d.as_str()).collect();
    let mut ii = rsp::IF_BANDWIDTHS_KHZ.iter().position(|k| *k == s.if_bandwidth_khz).unwrap_or(3);
    if selector(ui, skin, Id::unique("ifbw"), row(2.0, y + 12.0, 106.0), &mut ii, &if_refs, "IF BW MHz").changed() {
        s.if_bandwidth_khz = rsp::IF_BANDWIDTHS_KHZ[ii];
        *changed = true;
    }
    let span_hz = span(s);
    ui.painter().text(
        pos2(sec.center().x, sec.bottom() - 8.0),
        Align2::CENTER_BOTTOM,
        format!("SPAN {}   ·   {} / BIN", freq::span(span_hz), freq::span(span_hz / s.fft_size as f64)),
        egui::FontId::monospace(10.0),
        c32(skin.dim()),
    );
    y = sec.bottom() + 16.0;

    // The device: what it is, what it is doing, and whether the signal path is clean.
    let sec = Rect::from_min_size(pos2(x0, y), vec2(w, 132.0));
    section(ui, skin, sec, "DEVICE");
    let glass = Rect::from_min_max(pos2(x0 + 12.0, y + 18.0), pos2(x0 + w - 12.0, sec.bottom() - 12.0));
    controls::well(skin, glass, 6.0, 6.0);
    let (name, colour, on) = source_state(skin, s, radio);
    lamp(skin, pos2(glass.left() + 15.0, glass.top() + 15.0), 4.0, on, colour);
    let p = ui.painter();
    let text = skin.pal.display_text;
    super::side::caps(p, pos2(glass.left() + 27.0, glass.top() + 15.0), Align2::LEFT_CENTER, &name, 10.5, c32(text));
    let state = if !s.running {
        "STOPPED"
    } else if radio.playback.is_some() || radio.rsp_streaming() || s.source == Source::Demo {
        "RUNNING"
    } else {
        "WAITING"
    };
    super::side::caps(p, pos2(glass.right() - 10.0, glass.top() + 15.0), Align2::RIGHT_CENTER, state, 8.5, c32a(text, 0.55));
    let st = radio.stats;
    let gr = if s.agc == Agc::Off { s.if_gain_reduction } else { radio.agc_gr };
    let health = if radio.overloaded() {
        ("OVERLOAD: lower the LNA state or the IF gain".to_string(), skin.pal.red)
    } else if st.dropped_samples > 0 {
        (format!("{} samples dropped (the host fell behind)", st.dropped_samples), skin.pal.yellow)
    } else {
        ("signal path clean: no overload, nothing dropped".to_string(), skin.pal.green)
    };
    let lines = [
        (format!("IN    {:>7.3} MS/s   ·   {:>4.0} FFT/s", st.samples_per_s / 1e6, st.ffts_per_s), text),
        (format!("GAIN  LNA {}   ·   IF {gr:.0} dB{}", s.lna_state, if s.agc == Agc::Off { "" } else { " (AGC)" }), text),
        health,
    ];
    for (i, (l, c)) in lines.into_iter().enumerate() {
        let alpha = if i < 2 { 0.78 } else { 0.9 };
        p.text(
            pos2(glass.left() + 12.0, glass.top() + 36.0 + i as f32 * 17.0),
            Align2::LEFT_CENTER,
            l,
            egui::FontId::monospace(10.5),
            c32a(c, alpha),
        );
    }
    y = sec.bottom() + 16.0;
    connect(ui, skin, Rect::from_min_size(pos2(x0, y), vec2(w, 124.0)), s, radio, links, changed);
}

/// Links to other programs: the rigctl server, and the second audio output.
fn connect(ui: &mut Ui, skin: &mut Skin, sec: Rect, s: &mut Settings, radio: &Radio, links: &super::side::Links, changed: &mut bool) {
    section(ui, skin, sec, "CONNECT");
    let pal = skin.pal.clone();
    let x = sec.left() + 12.0;
    let inner_w = sec.width() - 24.0;
    let bw = 96.0;
    let p = ui.painter().clone();
    let status = |skin: &mut Skin, y: f32, text: &str, colour: [f32; 3], on: f32| {
        lamp(skin, pos2(x + bw + 16.0, y + 13.0), 3.5, on, colour);
        let clip = Rect::from_min_max(pos2(x + bw + 26.0, y), pos2(x + inner_w, y + 26.0));
        p.with_clip_rect(clip).text(
            pos2(clip.left(), y + 13.0),
            Align2::LEFT_CENTER,
            text,
            egui::FontId::monospace(10.5),
            c32a(pal.display_text, 0.8),
        );
    };

    // Rig control.
    let y = sec.top() + 18.0;
    let tip = format!(
        "a rigctld-compatible server, so WSJT-X, fldigi and loggers can read and set the frequency and mode.\nIn them choose \"Hamlib NET rigctl\", address 127.0.0.1:{}, PTT none.",
        s.rigctl_port
    );
    if button(ui, skin, Id::unique("rigctl"), Rect::from_min_size(pos2(x, y), vec2(bw, 26.0)), "RIGCTL", s.rigctl_on, ButtonStyle::Led)
        .on_hover_text(tip)
        .clicked()
    {
        s.rigctl_on = !s.rigctl_on;
        *changed = true;
    }
    let (text, colour, on) = match &links.rig {
        None => ("off · for WSJT-X, fldigi, loggers".to_string(), skin.dim(), 0.2),
        Some(st) if st.error.is_some() => (st.error.clone().unwrap_or_default(), pal.yellow, 1.0),
        Some(st) => match &st.listening {
            Some(addr) => (
                format!("{addr} · {} client{}", st.clients, if st.clients == 1 { "" } else { "s" }),
                pal.green,
                if st.clients > 0 { 1.0 } else { 0.45 },
            ),
            None => ("starting…".into(), pal.yellow, 0.6),
        },
    };
    status(skin, y, &text, colour, on);

    // The second audio output.
    let y = y + 34.0;
    if button(ui, skin, Id::unique("digi"), Rect::from_min_size(pos2(x, y), vec2(bw, 26.0)), "DIGI OUT", s.digi_on, ButtonStyle::Led)
        .on_hover_text("a second audio output for digital-mode programs: the receiver's audio before the mute, at its own level.\nWith SubFloor Cable, choose \"Monitor of SubFloor Cable\" as the input in WSJT-X or fldigi.")
        .clicked()
    {
        s.digi_on = !s.digi_on;
        *changed = true;
    }
    let (text, colour, on) = match radio.listener.digi_status() {
        None => ("off · audio for WSJT-X, fldigi".to_string(), skin.dim(), 0.2),
        Some(a) => match &a.error {
            Some(e) => (e.clone(), pal.yellow, 1.0),
            None if a.playing && s.digi_target == "cable" => ("playing into SubFloor Cable".into(), pal.green, 1.0),
            None if a.playing => ("playing".into(), pal.green, 1.0),
            None => ("connecting…".into(), pal.yellow, 0.6),
        },
    };
    status(skin, y, &text, colour, on);

    // Where it goes, and how loud.
    let y = y + 34.0;
    let mut targets: Vec<(String, String)> =
        vec![("cable".into(), "SubFloor Cable (virtual)".into()), ("default".into(), "Default output".into())];
    targets.extend(links.sinks.iter().map(|k| (k.name.clone(), k.description.clone())));
    if !targets.iter().any(|t| t.0 == s.digi_target) {
        targets.push((s.digi_target.clone(), s.digi_target.clone()));
    }
    let i = targets.iter().position(|t| t.0 == s.digi_target).unwrap_or(0);
    let sel = Rect::from_min_size(pos2(x, y), vec2(inner_w - 132.0, 26.0));
    controls::well(skin, sel, 6.0, 4.0);
    let prev = Rect::from_min_size(sel.min + vec2(3.0, 3.0), vec2(20.0, 20.0));
    let next = Rect::from_min_size(pos2(sel.right() - 23.0, sel.top() + 3.0), vec2(20.0, 20.0));
    let dim_ink = c32a(pal.display_text, 0.6);
    let mut pick = None;
    if super::side::chip(ui, prev, Id::unique("digi prev"), "‹", dim_ink, &pal).on_hover_text("previous output").clicked() {
        pick = Some((i + targets.len() - 1) % targets.len());
    }
    if super::side::chip(ui, next, Id::unique("digi next"), "›", dim_ink, &pal).on_hover_text("next output").clicked() {
        pick = Some((i + 1) % targets.len());
    }
    let label_clip = Rect::from_min_max(pos2(prev.right() + 4.0, sel.top()), pos2(next.left() - 4.0, sel.bottom()));
    p.with_clip_rect(label_clip).text(
        label_clip.center(),
        Align2::CENTER_CENTER,
        &targets[i].1,
        egui::FontId::proportional(11.5),
        c32(pal.display_text),
    );
    if let Some(j) = pick {
        s.digi_target = targets[j].0.clone();
        *changed = true;
    }
    skin.silk(&p, pos2(sel.right() + 10.0, y + 13.0), Align2::LEFT_CENTER, "LEVEL", 8.0, skin.dim());
    let fr = Rect::from_min_size(pos2(sec.right() - 12.0 - 84.0, y), vec2(84.0, 26.0));
    let mut level = s.digi_level;
    if fader(ui, skin, Id::unique("digi level"), fr, &mut level, 0.0, 1.0, false).on_hover_text(format!("{:.0} %", level * 100.0)).changed()
    {
        s.digi_level = level;
        *changed = true;
    }
}

/// The DISPLAY tab: the analyser and the waterfall, the view, and the display's overlays.
pub fn display_tab(ui: &mut Ui, skin: &mut Skin, area: Rect, s: &mut Settings, changed: &mut bool, colormap_changed: &mut bool) {
    let w = area.width();
    let x0 = area.left();
    let mut y = area.top();
    let cw = w / 3.0;
    let row = |i: f32, top: f32, h: f32| Rect::from_min_size(pos2(x0 + cw * i, top), vec2(cw, h));

    // Display.
    let sec = Rect::from_min_size(pos2(x0, y), vec2(w, 258.0));
    section(ui, skin, sec, "DISPLAY");
    let fft_labels: Vec<String> = FFT_SIZES.iter().map(|n| format!("{}K", n / 1024)).collect();
    let fft_refs: Vec<&str> = fft_labels.iter().map(|l| l.as_str()).collect();
    let mut fi = FFT_SIZES.iter().position(|n| *n == s.fft_size).unwrap_or(6);
    if selector(ui, skin, Id::unique("fft"), row(0.0, y + 12.0, 106.0), &mut fi, &fft_refs, "FFT SIZE").changed() {
        s.fft_size = FFT_SIZES[fi];
        *changed = true;
    }
    let windows: Vec<&str> = WindowKind::ALL.iter().map(|w| short_window(w.label())).collect();
    let mut wi = WindowKind::ALL.iter().position(|w| w.label() == s.window).unwrap_or(0);
    if selector(ui, skin, Id::unique("window"), row(1.0, y + 12.0, 106.0), &mut wi, &windows, "WINDOW").changed() {
        s.window = WindowKind::ALL[wi].label().to_string();
        *changed = true;
    }
    let maps: Vec<&str> = Colormap::ALL.iter().map(|c| short_map(c.label())).collect();
    let mut mi = Colormap::ALL.iter().position(|c| c.label() == s.colormap).unwrap_or(0);
    if selector(ui, skin, Id::unique("cmap"), row(2.0, y + 12.0, 106.0), &mut mi, &maps, "COLOURS").changed() {
        s.colormap = Colormap::ALL[mi].label().to_string();
        *colormap_changed = true;
        *changed = true;
    }
    let qw = w / 4.0;
    let cell = |i: f32| Rect::from_min_size(pos2(x0 + qw * i, y + 124.0), vec2(qw, 86.0));
    let mut speed = s.rows_per_sec;
    if knob(
        ui,
        skin,
        Id::unique("speed"),
        cell(0.0),
        &mut speed,
        KnobSpec { min: 2.0, max: 120.0, default: 30.0, log: true, step: 1.0, bipolar: false },
        "SPEED",
        |v| format!("{v:.0}/s"),
    )
    .changed()
    {
        s.rows_per_sec = speed;
        *changed = true;
    }
    let mut avg = s.averaging;
    if knob(ui, skin, Id::unique("avg"), cell(1.0), &mut avg, KnobSpec::linear(0.0, 0.95, 0.55, 0.05), "AVERAGE", |v| {
        format!("{:.0} %", v * 100.0)
    })
    .changed()
    {
        s.averaging = avg;
        *changed = true;
    }
    let mut floor = s.floor_db;
    if knob(ui, skin, Id::unique("floor"), cell(2.0), &mut floor, KnobSpec::linear(-160.0, -40.0, -118.0, 0.5), "FLOOR", |v| {
        format!("{v:.0} dB")
    })
    .changed()
    {
        s.floor_db = floor;
        s.auto_levels = false;
        *changed = true;
    }
    let mut range = s.range_db;
    if knob(ui, skin, Id::unique("range"), cell(3.0), &mut range, KnobSpec::linear(20.0, 120.0, 60.0, 1.0), "RANGE", |v| {
        format!("{v:.0} dB")
    })
    .changed()
    {
        s.range_db = range;
        *changed = true;
    }
    let bw4 = (w - 3.0 * 8.0) / 4.0;
    let by = y + 222.0;
    let toggles: [(&str, bool); 4] = [("AUTO LVL", s.auto_levels), ("PEAK", s.peak_hold), ("FILL", s.fill), ("PERSIST", s.persistence)];
    for (i, (name, on)) in toggles.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(x0 + i as f32 * (bw4 + 8.0), by), vec2(bw4, 27.0));
        if button(ui, skin, Id::unique(("disp", name)), r, name, on, ButtonStyle::Led).clicked() {
            match i {
                0 => s.auto_levels = !s.auto_levels,
                1 => s.peak_hold = !s.peak_hold,
                2 => s.fill = !s.fill,
                _ => s.persistence = !s.persistence,
            }
            *changed = true;
        }
    }
    y = sec.bottom() + 16.0;

    // The trackpad: two fingers zoom and pan the display.
    {
        let sec = Rect::from_min_size(pos2(x0, y), vec2(w, 66.0));
        section(ui, skin, sec, "TRACKPAD");
        let bw = 120.0;
        let r1 = Rect::from_min_size(pos2(x0 + 12.0, y + 18.0), vec2(bw, 27.0));
        if button(ui, skin, Id::unique("swipe zoom"), r1, "SWIPE ZOOMS", s.trackpad_zoom, ButtonStyle::Led)
            .on_hover_text("two fingers up and down zoom the display, sideways pan it.\nOff: they tune, like a mouse wheel.")
            .clicked()
        {
            s.trackpad_zoom = !s.trackpad_zoom;
            *changed = true;
        }
        let r2 = Rect::from_min_size(pos2(r1.right() + 8.0, y + 18.0), vec2(80.0, 27.0));
        if button(ui, skin, Id::unique("swipe invert"), r2, "INVERT", s.trackpad_invert, ButtonStyle::Led)
            .on_hover_text("zoom the other way round")
            .clicked()
        {
            s.trackpad_invert = !s.trackpad_invert;
            *changed = true;
        }
        let hint = if s.trackpad_zoom { "↕ zoom\n↔ pan" } else { "fingers tune" };
        ui.painter().text(
            pos2(sec.right() - 12.0, r1.center().y),
            Align2::RIGHT_CENTER,
            hint,
            egui::FontId::proportional(10.0),
            c32(skin.dim()),
        );
        y = sec.bottom() + 16.0;
    }

    // Overlays: what is drawn over the spectrum, the band plan's region, and the colour depth.
    let sec = Rect::from_min_size(pos2(x0, y), vec2(w, 134.0));
    section(ui, skin, sec, "OVERLAYS");
    let inner_l = x0 + 12.0;
    let inner_w = w - 24.0;
    let bw3 = (inner_w - 2.0 * 8.0) / 3.0;
    let toggles: [(&str, bool, &str); 3] = [
        ("BANDS", s.show_bands, "the band plan along the spectrum (L)"),
        ("FLAGS", s.show_bookmarks, "bookmark flags on the spectrum"),
        ("UTC", s.show_times, "UTC time marks down the waterfall (T)"),
    ];
    for (i, (name, on, tip)) in toggles.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner_l + i as f32 * (bw3 + 8.0), y + 18.0), vec2(bw3, 27.0));
        if button(ui, skin, Id::unique(("ovl", i)), r, name, on, ButtonStyle::Led).on_hover_text(tip).clicked() {
            match i {
                0 => s.show_bands = !s.show_bands,
                1 => s.show_bookmarks = !s.show_bookmarks,
                _ => s.show_times = !s.show_times,
            }
            *changed = true;
        }
    }
    let label_w = 62.0;
    let p = ui.painter().clone();
    let ry = y + 58.0;
    skin.silk(&p, pos2(inner_l, ry + 11.0), Align2::LEFT_CENTER, "REGION", 8.5, skin.dim());
    let auto_region = crate::bandplan::region_from_timezone();
    let auto = format!("AUTO {auto_region}");
    let rr = Rect::from_min_size(pos2(inner_l + label_w, ry), vec2(inner_w - label_w, 22.0));
    if let Some(r) =
        super::side::choice_row(ui, skin, Id::unique("region"), rr, s.band_region, &[(0, auto.as_str()), (1, "R1"), (2, "R2"), (3, "R3")])
    {
        s.band_region = r;
        *changed = true;
    }
    let dy = ry + 32.0;
    skin.silk(&p, pos2(inner_l, dy + 11.0), Align2::LEFT_CENTER, "DEPTH", 8.5, skin.dim());
    let dr = Rect::from_min_size(pos2(inner_l + label_w, dy), vec2(inner_w - label_w, 22.0));
    let depth = s.color_depth.clone();
    if let Some(d) =
        super::side::choice_row(ui, skin, Id::unique("depth"), dr, depth.as_str(), &[("auto", "AUTO"), ("8", "8-BIT"), ("10", "10-BIT")])
    {
        s.color_depth = d.to_string();
        *changed = true;
    }
    p.text(
        pos2(sec.right() - 12.0, sec.bottom() - 7.0),
        Align2::RIGHT_BOTTOM,
        "depth applies at the next start",
        egui::FontId::proportional(9.5),
        c32(skin.dim()),
    );
}

fn short_window(label: &str) -> &str {
    match label {
        "B-HARRIS" => "B-H",
        "NUTTALL" => "NUT",
        "FLAT-TOP" => "FLAT",
        other => other,
    }
}

fn short_map(label: &str) -> &str {
    match label {
        "SUBFLOOR" => "SF",
        "THEME" => "THM",
        "TURBO" => "TRB",
        "VIRIDIS" => "VIR",
        "MAGMA" => "MAG",
        "INFERNO" => "INF",
        "GREY" => "GRY",
        other => other,
    }
}

// MARK: The receiver section, under the display

pub const RX_H: f32 = 112.0;
/// The view bar above the receiver section.
pub const VIEW_H: f32 = 46.0;

/// The view bar, always in reach: the span, FULL, zoom out and in, a long zoom fader, and CENTRE.
pub fn view_bar(ui: &Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, changed: &mut bool) {
    let full = span(s);
    let (vstart, vspan) = view(s);
    let h = 30.0;
    let y = rect.top() + 12.0;
    let mut x = rect.left() + 22.0;
    // Zoom round the VFO while it is in view (it stays where it is), else round the middle.
    let around = if s.vfo_hz >= vstart && s.vfo_hz <= vstart + vspan { s.vfo_hz } else { vstart + vspan / 2.0 };

    // The span, as on a VFD.
    let readout = Rect::from_min_size(pos2(x, y), vec2(168.0, h));
    controls::well(skin, readout, 6.0, 6.0);
    let p = ui.painter();
    let ink = c32(skin.pal.vfd);
    p.text(pos2(readout.left() + 10.0, readout.center().y), Align2::LEFT_CENTER, freq::span(vspan), egui::FontId::monospace(13.0), ink);
    p.text(
        pos2(readout.right() - 10.0, readout.center().y),
        Align2::RIGHT_CENTER,
        format!("×{}", trim_zoom(full / vspan)),
        egui::FontId::monospace(11.0),
        c32a(skin.pal.vfd, 0.65),
    );
    x = readout.right() + 12.0;

    let button_at = |x: &mut f32, w: f32| {
        let r = Rect::from_min_size(pos2(*x, y), vec2(w, h));
        *x += w + 8.0;
        r
    };
    if button(ui, skin, Id::unique("view full"), button_at(&mut x, 64.0), "FULL", s.view.is_none(), ButtonStyle::Led)
        .on_hover_text("the whole span (0, or double-click the display)")
        .clicked()
    {
        s.view = None;
        *changed = true;
    }
    if button(ui, skin, Id::unique("view out"), button_at(&mut x, 40.0), "−", false, ButtonStyle::Led)
        .on_hover_text("zoom out (X)")
        .clicked()
    {
        display::zoom(s, 2.0, around);
        *changed = true;
    }
    // CENTRE and + sit at the right; the fader takes what is between.
    let ctr = Rect::from_min_size(pos2(rect.right() - 22.0 - 92.0, y), vec2(92.0, h));
    let zin = Rect::from_min_size(pos2(ctr.left() - 8.0 - 40.0, y), vec2(40.0, h));
    let fr = Rect::from_min_max(pos2(x + 4.0, y), pos2(zin.left() - 12.0, y + h));
    let mut z = (full / vspan).log2();
    let resp = fader(ui, skin, Id::unique("view zoom"), fr, &mut z, 0.0, 12.0, false);
    if resp.double_clicked() {
        s.view = None;
        *changed = true;
    } else if resp.changed() {
        let width = full / 2f64.powf(z);
        display::zoom(s, width / vspan, around);
        *changed = true;
    }
    resp.on_hover_text("zoom: drag, or the wheel; double-click for the whole span.\nOn the display, two fingers up and down zoom too.");
    for (i, label) in ["1", "4", "16", "64", "256", "1K", "4K"].iter().enumerate() {
        let f = i as f32 * 2.0 / 12.0;
        let cap = fr.height() * 0.52;
        let tx = fr.left() + cap * 0.5 + (fr.width() - cap) * f;
        skin.silk(p, pos2(tx, fr.bottom() + 1.0), Align2::CENTER_TOP, label, 6.5, skin.dim());
    }
    if button(ui, skin, Id::unique("view in"), zin, "+", false, ButtonStyle::Led).on_hover_text("zoom in (Z)").clicked() {
        display::zoom(s, 0.5, around);
        *changed = true;
    }
    if button(ui, skin, Id::unique("view centre"), ctr, "CENTRE", false, ButtonStyle::Led)
        .on_hover_text("put the VFO in the middle (C)")
        .clicked()
    {
        display::centre(s);
        *changed = true;
    }
}

/// `2`, `4.5`, `128`, `1.2K`.
fn trim_zoom(z: f64) -> String {
    if z >= 1000.0 {
        format!("{:.1}K", z / 1000.0)
    } else if z >= 10.0 {
        format!("{z:.0}")
    } else {
        format!("{z:.1}").trim_end_matches(".0").to_string()
    }
}

/// The receiver section, at the bottom of `plate` (the faceplate it shares with the view bar).
pub fn receiver(ui: &Ui, skin: &mut Skin, plate: Rect, s: &mut Settings, radio: &Radio, changed: &mut bool) {
    faceplate(skin, plate, 31);
    let rect = Rect::from_min_max(pos2(plate.left(), plate.bottom() - RX_H), plate.max);
    let top = rect.top() + 16.0;
    let h = rect.height() - 24.0;
    let cell_h = h - 8.0;
    let mut x = rect.left() + 18.0;
    // Roomy when the window allows, compact otherwise (the RECORD group must fit at 1400 points).
    let roomy = rect.width() >= 1100.0;
    let gap = if roomy { 12.0 } else { 8.0 };
    let knob_w = if roomy { 92.0 } else { 80.0 };
    let col_w = 72.0;
    // A group: an engraved frame with its title, `w` wide.
    let group = |ui: &Ui, skin: &mut Skin, x: &mut f32, w: f32, title: &str| -> Rect {
        let r = Rect::from_min_size(pos2(*x, top), vec2(w, h));
        section(ui, skin, r, title);
        *x += w + gap;
        r
    };
    let cell = |g: Rect, dx: f32, w: f32| Rect::from_min_size(pos2(g.left() + dx, g.top() + 6.0), vec2(w, cell_h));
    let column = |g: Rect, dx: f32, i: usize, n: usize| {
        let bh = ((cell_h - 10.0 - (n as f32 - 1.0) * 5.0) / n as f32).min(26.0);
        Rect::from_min_size(pos2(g.left() + dx + 4.0, g.top() + 14.0 + i as f32 * (bh + 5.0)), vec2(col_w - 12.0, bh))
    };

    // Audio: AF gain and mute.
    let g = group(ui, skin, &mut x, knob_w + col_w + 8.0, "AUDIO");
    let mut vol = s.volume;
    if knob(ui, skin, Id::unique("af"), cell(g, 4.0, knob_w), &mut vol, KnobSpec::linear(0.0, 1.0, 0.6, 0.0), "AF GAIN", |v| {
        if v <= 0.0 { "off".into() } else { format!("{:.0} dB", (v - 1.0) * 40.0) }
    })
    .changed()
    {
        s.volume = vol;
        *changed = true;
    }
    if button(ui, skin, Id::unique("mute"), column(g, knob_w + 4.0, 0, 2), "MUTE", s.mute, ButtonStyle::Led).clicked() {
        s.mute = !s.mute;
        *changed = true;
    }
    let audio = radio.listener.audio_status();
    let ok = audio.error.is_none() && audio.playing;
    let lc = column(g, knob_w + 4.0, 1, 2).left_center() + vec2(8.0, 0.0);
    lamp(skin, lc, 4.0, if ok { 1.0 } else { 0.8 }, if ok { skin.pal.green } else { skin.pal.red });
    skin.silk(ui.painter(), lc + vec2(9.0, 0.0), Align2::LEFT_CENTER, if ok { "OUT" } else { "NO OUT" }, 7.5, skin.dim());

    // Squelch: threshold, on/off and an "open" lamp.
    let g = group(ui, skin, &mut x, knob_w + col_w + 8.0, "SQUELCH");
    let mut sq = s.squelch_db;
    if knob(ui, skin, Id::unique("sql"), cell(g, 4.0, knob_w), &mut sq, KnobSpec::linear(-140.0, -20.0, -90.0, 1.0), "LEVEL", |v| {
        format!("{v:.0} dB")
    })
    .changed()
    {
        s.squelch_db = sq;
        s.squelch_on = true;
        *changed = true;
    }
    if button(ui, skin, Id::unique("sqlon"), column(g, knob_w + 4.0, 0, 2), "SQL", s.squelch_on, ButtonStyle::Led).clicked() {
        s.squelch_on = !s.squelch_on;
        *changed = true;
    }
    let open = radio.listener.squelch_open.load(std::sync::atomic::Ordering::Relaxed);
    let lc = column(g, knob_w + 4.0, 1, 2).left_center() + vec2(8.0, 0.0);
    lamp(skin, lc, 4.0, if open { 1.0 } else { 0.0 }, skin.pal.green);
    skin.silk(ui.painter(), lc + vec2(9.0, 0.0), Align2::LEFT_CENTER, "OPEN", 7.5, skin.dim());

    // The receiver's AGC: four keys in a 2 × 2 block.
    let g = group(ui, skin, &mut x, 2.0 * col_w + 4.0, "AGC");
    for (i, a) in RxAgc::ALL.into_iter().enumerate() {
        let r = column(g, (i % 2) as f32 * (col_w - 4.0), i / 2, 2);
        if button(ui, skin, Id::unique(("rxagc", i)), r, a.label(), s.rx_agc == a, ButtonStyle::Led).clicked() && s.rx_agc != a {
            s.rx_agc = a;
            *changed = true;
        }
    }

    // Noise: blanker, reduction, notch.
    let g = group(ui, skin, &mut x, col_w + 2.0 * knob_w + 8.0, "NOISE");
    for (i, (name, on)) in [("NB", s.nb_on), ("NR", s.nr_on), ("NOTCH", s.notch)].into_iter().enumerate() {
        if button(ui, skin, Id::unique(("noise", i)), column(g, 0.0, i, 3), name, on, ButtonStyle::Led).clicked() {
            match i {
                0 => s.nb_on = !s.nb_on,
                1 => s.nr_on = !s.nr_on,
                _ => s.notch = !s.notch,
            }
            *changed = true;
        }
    }
    let mut nb = s.nb_level;
    if knob(ui, skin, Id::unique("nblevel"), cell(g, col_w, knob_w), &mut nb, KnobSpec::linear(0.0, 1.0, 0.5, 0.05), "BLANKER", |v| {
        format!("{:.0} %", v * 100.0)
    })
    .changed()
    {
        s.nb_level = nb;
        s.nb_on = true;
        *changed = true;
    }
    let mut nr = s.nr_strength;
    if knob(
        ui,
        skin,
        Id::unique("nrlevel"),
        cell(g, col_w + knob_w, knob_w),
        &mut nr,
        KnobSpec::linear(0.0, 1.0, 0.5, 0.05),
        "REDUCTION",
        |v| {
            if v < 1.0 / 3.0 {
                "light".into()
            } else if v <= 2.0 / 3.0 {
                "medium".into()
            } else {
                "strong".into()
            }
        },
    )
    .changed()
    {
        s.nr_strength = nr;
        s.nr_on = true;
        *changed = true;
    }

    // Mode settings: CW pitch and FM de-emphasis.
    let g = group(ui, skin, &mut x, knob_w + col_w + 8.0, "MODE");
    let mut pitch = s.cw_pitch;
    if knob(
        ui,
        skin,
        Id::unique("pitch"),
        cell(g, 2.0, knob_w),
        &mut pitch,
        KnobSpec::linear(300.0, 1200.0, 700.0, 10.0),
        "CW PITCH",
        |v| format!("{v:.0} Hz"),
    )
    .changed()
    {
        s.cw_pitch = pitch;
        *changed = true;
    }
    // FM de-emphasis: 50 µs in Europe, 75 µs in the Americas.
    const DEEMPH: [(f64, &str); 3] = [(0.0, "FM FLAT"), (50.0, "FM 50µs"), (75.0, "FM 75µs")];
    for (i, (us, name)) in DEEMPH.into_iter().enumerate() {
        if button(
            ui,
            skin,
            Id::unique(("deemph", i)),
            column(g, knob_w + 4.0, i, 3),
            name,
            (s.deemphasis_us - us).abs() < 1.0,
            ButtonStyle::Led,
        )
        .clicked()
        {
            s.deemphasis_us = us;
            *changed = true;
        }
    }

    // Record: audio, IQ and auto (on the squelch).
    let g = group(ui, skin, &mut x, col_w + 6.0, "RECORD");
    let audio = radio.listener.audio_rec.status();
    let iq = radio.listener.iq_rec.status();
    let manual_audio = audio.recording && !audio.auto;
    if button(ui, skin, Id::unique("rec-audio"), column(g, 2.0, 0, 3), "● REC", manual_audio, ButtonStyle::Led)
        .on_hover_text("record the audio, from the pre-roll back (R)")
        .clicked()
    {
        toggle_audio_recording(radio);
    }
    if button(ui, skin, Id::unique("rec-iq"), column(g, 2.0, 1, 3), "IQ REC", iq.recording, ButtonStyle::Led)
        .on_hover_text("record the IQ, from the pre-roll back (Shift+R)")
        .clicked()
    {
        toggle_iq_recording(radio);
    }
    let auto_tip =
        if s.squelch_on { "record whenever the squelch opens" } else { "record whenever the squelch opens (turns the squelch on)" };
    if button(ui, skin, Id::unique("rec-auto"), column(g, 2.0, 2, 3), "AUTO", s.auto_record, ButtonStyle::Led)
        .on_hover_text(auto_tip)
        .clicked()
    {
        s.auto_record = !s.auto_record;
        if s.auto_record {
            s.squelch_on = true;
        }
        *changed = true;
    }
}

/// Starts or stops a manual audio recording.
pub fn toggle_audio_recording(radio: &Radio) {
    let r = &radio.listener.audio_rec;
    if r.status().recording { r.stop() } else { r.start() }
}

pub fn toggle_iq_recording(radio: &Radio) {
    let r = &radio.listener.iq_rec;
    if r.status().recording { r.stop() } else { r.start() }
}

// MARK: The status strip

/// The status strip. Its STATS and KEYS labels are buttons (a MacBook has no F12 or F1).
#[allow(clippy::too_many_arguments)]
pub fn status(ui: &Ui, skin: &mut Skin, rect: Rect, s: &mut Settings, radio: &Radio, theme_name: &str, fps: f32, help: &mut bool) {
    skin.push(
        Widget::new(Kind::Panel, skin.px(rect))
            .c1(rgba(super::super::theme::mix(skin.pal.face, [0.0; 3], 0.25), 1.0))
            .c2([0.6, 0.4, 0.0, 0.0])
            .seed(5),
    );
    let p = ui.painter();
    let y = rect.center().y;
    let st = radio.stats;
    let source = match (&s.source, radio.rsp_status.as_ref()) {
        _ if radio.playback.is_some() => {
            let p = radio.playback.as_ref().expect("playing");
            format!("FILE {:.2} MS/s", p.info.rate / 1e6)
        }
        (Source::Rsp, Some(st)) if radio.rsp_streaming() => {
            st.info.as_ref().map(|i| format!("{} {}", i.model.name(), i.serial)).unwrap_or_else(|| "RSP".into())
        }
        (Source::Rsp, _) => "DEMO BAND (NO RSP)".into(),
        (Source::Demo, _) => "DEMO BAND".into(),
    };
    let audio = radio.listener.audio_status();
    let audio_text = match &audio.error {
        Some(e) => format!("AUDIO: {e}"),
        None if audio.stalled_s.is_some() => {
            format!("AUDIO: waiting for the sound device to play ({:.0} s)", audio.stalled_s.unwrap_or(0.0))
        }
        None if audio.unattached => "AUDIO: waiting for PipeWire to connect an output device".into(),
        None if audio.playing => match audio.server_ms {
            Some(server) => format!("AUDIO {:.0} + {server:.0} ms", audio.buffered_ms),
            None => format!("AUDIO {:.0} ms", audio.buffered_ms),
        },
        None if audio.connecting => "AUDIO: connecting to the sound server".into(),
        None => "AUDIO: starting".into(),
    };
    let left = format!(
        "{source}  ·  {}  ·  {:.2} MS/s  ·  FFT {}  ·  {:.0} FFT/s  ·  {} rows/s  ·  {audio_text}",
        if s.running { "RUNNING" } else { "STOPPED" },
        st.samples_per_s / 1e6,
        s.fft_size,
        st.ffts_per_s,
        s.rows_per_sec.round()
    );
    p.text(pos2(rect.left() + 12.0, y), Align2::LEFT_CENTER, left, egui::FontId::monospace(10.0), c32(skin.dim()));
    // Clickable labels, right to left: KEYS, STATS.
    let mut x = rect.right() - 10.0;
    for (i, (label, on)) in [("? KEYS", *help), ("I STATS", s.show_perf)].into_iter().enumerate() {
        let font = egui::FontId::monospace(10.0);
        let w = p.layout_no_wrap(label.to_string(), font.clone(), egui::Color32::WHITE).size().x + 14.0;
        let r = Rect::from_min_size(pos2(x - w, rect.top() + 3.0), vec2(w, rect.height() - 6.0));
        let resp = ui.interact(r, Id::unique(("status", i)), Sense::click());
        let col = if on {
            skin.pal.accent
        } else if resp.hovered() {
            skin.face_text()
        } else {
            skin.dim()
        };
        if resp.hovered() || on {
            p.rect_stroke(r, 4.0, egui::Stroke::new(1.0, c32a(col, 0.6)), egui::StrokeKind::Inside);
        }
        p.text(r.center(), Align2::CENTER_CENTER, label, font, c32(col));
        if resp.clicked() {
            if i == 0 {
                *help = !*help;
            } else {
                s.show_perf = !s.show_perf;
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        x -= w + 6.0;
    }
    let right = format!("{theme_name}  ·  {fps:.0} fps");
    p.text(pos2(x - 6.0, y), Align2::RIGHT_CENTER, right, egui::FontId::monospace(10.0), c32(skin.dim()));
    if st.dropped_samples > 0 {
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("dropped {} samples", st.dropped_samples),
            egui::FontId::monospace(10.0),
            c32(skin.pal.red),
        );
    }
}
