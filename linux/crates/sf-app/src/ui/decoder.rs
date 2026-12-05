//! The DECODE tab (D): the mode (off, FT8, WSPR, CW, PSK31), how the decoder is doing, and what it
//! has decoded. FT8 and WSPR list each slot's messages, newest first, with a filter; CW and PSK31
//! show each signal's text.

use super::controls::{ButtonStyle, button, lamp, section, well};
use super::side::{self, caps};
use super::{Palette, Skin, c32, c32a};
use crate::radio::Radio;
use crate::settings::{Mode, Settings};
use egui::{Align2, CornerRadius, FontFamily, FontId, Id, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use sf_modem::ModeId;

/// Where a mode is used, for the hint under the mode buttons.
fn hint(mode: Option<ModeId>) -> &'static str {
    match mode {
        None => {
            "Pick a mode. The decoder reads 300–3300 Hz above the VFO (in CW mode, above the VFO less the pitch), whatever you listen to. Every decode is also logged."
        }
        Some(ModeId::Ft8) => {
            "Tune USB to an FT8 dial: 14.074, 7.074, 10.136, 18.100, 21.074 or 28.074 MHz. Slots are 15 s, on the quarter minute."
        }
        Some(ModeId::Wspr) => "Tune USB to a WSPR dial: 14.0956, 7.0386 or 10.1387 MHz. Slots are 2 minutes, on even minutes.",
        Some(ModeId::Cw) => "Tune CW near the signals. Each one found in the box gets its own decoder and a marker on the spectrum.",
        Some(ModeId::Psk31) => {
            "Tune USB near 14.070 or 7.040 MHz. Each signal found in the box gets its own decoder and a marker on the spectrum."
        }
        Some(ModeId::Rtty) => "",
    }
}

/// The box's audio range, Hz above the dial.
const BOX: (f64, f64) = (300.0, 3300.0);

pub fn tab(ui: &mut Ui, skin: &mut Skin, area: Rect, s: &mut Settings, radio: &Radio, changed: &mut bool) {
    let pal = skin.pal.clone();
    let base = Id::unique("decoder panel");
    let x0 = area.left();
    let w = area.width();
    let inner_l = x0 + 12.0;
    let inner_w = w - 24.0;
    let filter_id = base.with("filter");
    let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();

    // MARK: Mode
    let sec = Rect::from_min_size(pos2(x0, area.top()), vec2(w, 200.0));
    section(ui, skin, sec, "DECODER");
    let y = sec.top() + 18.0;
    let modes: [(Option<ModeId>, &str, &str); 5] = [
        (None, "OFF", "no decoding"),
        (Some(ModeId::Ft8), "FT8", "FT8: 15 s slots, every message in the box"),
        (Some(ModeId::Wspr), "WSPR", "WSPR: 2 minute slots"),
        (Some(ModeId::Cw), "CW", "Morse: each signal in the box"),
        (Some(ModeId::Psk31), "PSK31", "PSK31: each signal in the box"),
    ];
    let gap = 5.0;
    let bw = (inner_w - gap * 4.0) / 5.0;
    for (i, (m, label, tip)) in modes.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner_l + i as f32 * (bw + gap), y), vec2(bw, 28.0));
        if button(ui, skin, base.with(("mode", i)), r, label, s.decoder == m, ButtonStyle::Led).on_hover_text(tip).clicked()
            && s.decoder != m
        {
            s.decoder = m;
            // FT8, WSPR and PSK31 are heard on USB.
            if m.is_some_and(|m| m != ModeId::Cw) && s.mode != Mode::Usb && s.mode != Mode::Cw {
                s.mode = Mode::Usb;
                s.bandwidth_hz = Mode::Usb.default_bandwidth();
            }
            *changed = true;
        }
    }
    // Status behind glass: the mode and dial, the slot clock or the signals, and the box.
    let glass = Rect::from_min_size(pos2(inner_l, y + 38.0), vec2(inner_w, 84.0));
    well(skin, glass, 6.0, 6.0);
    let p = ui.painter().clone();
    let text = pal.display_text;
    let mode = s.decoder;
    let view = radio.modem.view.lock().unwrap();
    let now = sf_record::time::now();
    lamp(
        skin,
        pos2(glass.left() + 14.0, glass.top() + 14.0),
        4.0,
        if mode.is_some() { 1.0 } else { 0.25 },
        if mode.is_some() { pal.green } else { pal.red },
    );
    let title = match mode {
        Some(m) => m.label().to_string(),
        None => "DECODER OFF".into(),
    };
    let t = caps(&p, pos2(glass.left() + 26.0, glass.top() + 14.0), Align2::LEFT_CENTER, &title, 10.5, c32(text));
    if mode.is_some() {
        let dial = s.decoder_dial();
        p.text(
            pos2(t.right() + 10.0, glass.top() + 14.0),
            Align2::LEFT_CENTER,
            format!("{:.4} MHz dial", dial / 1e6),
            FontId::monospace(10.5),
            c32a(text, 0.65),
        );
    }
    let (line1, line2) = match mode {
        None => ("Choose a mode above.".to_string(), String::new()),
        Some(m) if m.is_slot_mode() => {
            let next = view.next_slot.map(|t| t + m.slot_seconds() - now).filter(|v| *v > 0.0);
            let l1 = match next {
                Some(sec) => format!("listening · next decode in {sec:.0} s"),
                None => "waiting for a whole slot".into(),
            };
            let mut l2 = match view.last_slot {
                Some((start, n)) => {
                    let u = sf_record::time::utc(start);
                    format!("last slot {:02}:{:02}:{:02}Z: {n} decoded", u.hour, u.minute, u.second)
                }
                None => "nothing decoded yet".into(),
            };
            if view.skipped > 0 {
                l2.push_str(&format!(" · {} skipped", view.skipped));
            }
            (l1, l2)
        }
        Some(_) => {
            let decoding = view.tracks.iter().filter(|t| t.3).count();
            (format!("{} signals in the box · {decoding} decoding", view.tracks.len()), format!("{} with text", view.streams.len()))
        }
    };
    p.text(pos2(glass.left() + 12.0, glass.top() + 34.0), Align2::LEFT_CENTER, line1, FontId::monospace(10.5), c32(pal.accent));
    p.text(pos2(glass.left() + 12.0, glass.top() + 50.0), Align2::LEFT_CENTER, line2, FontId::monospace(10.5), c32a(text, 0.6));
    // The box, 300–3300 Hz: the signals followed, or how far through the slot we are.
    let scale = Rect::from_min_max(pos2(glass.left() + 12.0, glass.bottom() - 16.0), pos2(glass.right() - 12.0, glass.bottom() - 9.0));
    if mode.is_some() {
        p.rect_filled(scale, CornerRadius::same(2), c32a(text, 0.08));
    }
    match mode {
        Some(m) if m.is_slot_mode() => {
            if let Some(start) = view.next_slot {
                let f = ((now - start) / m.slot_seconds()).clamp(0.0, 1.0) as f32;
                let fill = Rect::from_min_max(scale.min, pos2(scale.left() + scale.width() * f, scale.bottom()));
                p.rect_filled(fill, CornerRadius::same(2), c32a(pal.accent, 0.7));
            }
        }
        Some(_) => {
            for k in 1..6 {
                let x = scale.left() + scale.width() * (k as f32 * 500.0 / 3000.0);
                p.vline(x, scale.y_range(), Stroke::new(1.0, c32a(text, 0.15)));
            }
            for (_, rf, snr, decoding) in &view.tracks {
                let off = rf - view.dial_hz;
                let f = ((off - BOX.0) / (BOX.1 - BOX.0)).clamp(0.0, 1.0) as f32;
                let x = scale.left() + scale.width() * f;
                let col = if *decoding { c32(pal.green) } else { c32a(text, 0.5) };
                p.rect_filled(Rect::from_center_size(pos2(x, scale.center().y), vec2(3.0, 11.0)), CornerRadius::same(1), col);
                let _ = snr;
            }
        }
        None => {}
    }
    // The hint for the mode.
    let hint_y = glass.bottom() + 9.0;
    let galley = p.layout(hint(mode).to_string(), FontId::proportional(10.5), c32(skin.dim()), inner_w);
    p.galley(pos2(inner_l, hint_y), galley, c32(skin.dim()));

    // MARK: Decodes
    let sec = Rect::from_min_max(pos2(x0, sec.bottom() + 16.0), area.max);
    section(ui, skin, sec, "DECODES");
    let y = sec.top() + 18.0;
    let bw = 58.0;
    let log_r = Rect::from_min_size(pos2(inner_l + inner_w - bw, y), vec2(bw, 26.0));
    let clear_r = Rect::from_min_size(pos2(log_r.left() - 6.0 - bw, y), vec2(bw, 26.0));
    let slot_mode = mode.is_some_and(|m| m.is_slot_mode());
    let find = Rect::from_min_max(pos2(inner_l, y), pos2(clear_r.left() - 8.0, y + 26.0));
    let hint_text = if slot_mode { "filter: call, grid, CQ…" } else { "filter the text…" };
    side::field(ui, skin, find, filter_id.with("field"), &mut filter, hint_text);
    let mut clear = false;
    if button(ui, skin, base.with("clear"), clear_r, "CLEAR", false, ButtonStyle::Led)
        .on_hover_text("clear the list (the log keeps everything)")
        .clicked()
    {
        clear = true;
    }
    let log = crate::modem::log_path();
    if button(ui, skin, base.with("log"), log_r, "LOG", false, ButtonStyle::Led).on_hover_text(log.display().to_string()).clicked() {
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let target = if log.exists() { log.clone() } else { log.parent().map(|d| d.to_path_buf()).unwrap_or_default() };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    let list_r = Rect::from_min_max(pos2(inner_l, y + 36.0), pos2(inner_l + inner_w, sec.bottom() - 12.0));
    let mut g = side::glass(ui, skin, list_r);
    let words: Vec<String> = filter.to_uppercase().split_whitespace().map(String::from).collect();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut g, |ui| match mode {
        None => side::empty(ui, &pal, "DECODER OFF", "Choose FT8, WSPR, CW or PSK31 above."),
        Some(m) if m.is_slot_mode() => slot_list(ui, &pal, &view, m, &words),
        Some(_) => stream_list(ui, &pal, &view, &words),
    });
    drop(view);
    if clear {
        let mut v = radio.modem.view.lock().unwrap();
        v.heard.clear();
        v.streams.clear();
        v.last_slot = None;
        v.skipped = 0;
    }
    ui.data_mut(|d| d.insert_temp(filter_id, filter));
}

/// FT8 and WSPR: each slot's messages under its time, newest first. CQs are green.
fn slot_list(ui: &mut Ui, pal: &Palette, view: &crate::modem::ModemView, mode: ModeId, words: &[String]) {
    let mut last_slot = f64::NAN;
    let mut shown = 0;
    let mono = FontId::monospace(11.0);
    for h in view.heard.iter().rev().filter(|h| h.decode.mode == mode) {
        if !words.iter().all(|w| h.decode.message.contains(w.as_str())) {
            continue;
        }
        if h.decode.slot_start != last_slot {
            last_slot = h.decode.slot_start;
            let u = sf_record::time::utc(last_slot);
            let n = view.heard.iter().filter(|x| x.decode.slot_start == last_slot && x.decode.mode == mode).count();
            ui.add_space(if shown == 0 { 0.0 } else { 5.0 });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
            let p = ui.painter();
            let t = caps(
                p,
                pos2(r.left() + 2.0, r.center().y),
                Align2::LEFT_CENTER,
                &format!("{:02}:{:02}:{:02}Z", u.hour, u.minute, u.second),
                8.5,
                c32(pal.accent),
            );
            let t2 = caps(
                p,
                pos2(t.right() + 8.0, r.center().y),
                Align2::LEFT_CENTER,
                &format!("{:.4} MHZ · {n}", h.dial_hz / 1e6),
                8.0,
                c32a(pal.display_text, 0.45),
            );
            p.hline(t2.right() + 8.0..=r.right() - 2.0, r.center().y, Stroke::new(1.0, c32a(pal.display_text, 0.10)));
        }
        let d = &h.decode;
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::hover());
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(r, CornerRadius::same(3), c32a(pal.display_text, 0.06));
        }
        let cq = d.message.starts_with("CQ ");
        let snr_col = if d.snr_db >= 0.0 {
            c32(pal.green)
        } else if d.snr_db >= -15.0 {
            c32a(pal.display_text, 0.7)
        } else {
            c32a(pal.display_text, 0.45)
        };
        p.text(pos2(r.left() + 30.0, r.center().y), Align2::RIGHT_CENTER, format!("{:+.0}", d.snr_db), mono.clone(), snr_col);
        p.text(
            pos2(r.left() + 68.0, r.center().y),
            Align2::RIGHT_CENTER,
            format!("{:.0}", d.frequency_hz),
            mono.clone(),
            c32a(pal.display_text, 0.5),
        );
        let msg_col = if cq { c32(pal.green) } else { c32(pal.display_text) };
        p.with_clip_rect(r).text(pos2(r.left() + 78.0, r.center().y), Align2::LEFT_CENTER, &d.message, mono.clone(), msg_col);
        resp.on_hover_text(format!(
            "{}\n{:+.0} dB SNR · {:+.1} s · {:.0} Hz above the dial ({:.6} MHz)",
            d.message,
            d.snr_db,
            d.time_offset,
            d.frequency_hz,
            (h.dial_hz + d.frequency_hz) / 1e6
        ));
        shown += 1;
        if shown >= 400 {
            break;
        }
    }
    if shown == 0 {
        if words.is_empty() {
            side::empty(ui, pal, "NOTHING DECODED YET", "Decodes appear at the end of each slot.");
        } else {
            side::empty(ui, pal, "NOTHING MATCHES", "Try a call, a grid square or CQ.");
        }
    }
}

/// CW and PSK31: each signal's text, lowest frequency first.
fn stream_list(ui: &mut Ui, pal: &Palette, view: &crate::modem::ModemView, words: &[String]) {
    let mut streams: Vec<_> = view.streams.iter().filter(|st| words.iter().all(|w| st.text.to_uppercase().contains(w.as_str()))).collect();
    streams.sort_by(|a, b| a.rf_hz.total_cmp(&b.rf_hz));
    if streams.is_empty() {
        if words.is_empty() {
            side::empty(ui, pal, "NO TEXT YET", "Signals show as markers on the spectrum while they are followed.");
        } else {
            side::empty(ui, pal, "NOTHING MATCHES", "Try a word or a call.");
        }
        return;
    }
    let now = sf_record::time::now();
    for st in streams {
        egui::Frame::new().fill(c32a(pal.display_text, 0.04)).corner_radius(5).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
            let p = ui.painter();
            let live = now - st.updated < 5.0;
            p.circle_filled(pos2(r.left() + 4.0, r.center().y), 3.0, if live { c32(pal.green) } else { c32a(pal.display_text, 0.3) });
            let t = p.text(
                pos2(r.left() + 13.0, r.center().y),
                Align2::LEFT_CENTER,
                format!("{:.4} MHz", st.rf_hz / 1e6),
                FontId::monospace(10.5),
                c32(pal.accent),
            );
            caps(p, pos2(t.right() + 8.0, r.center().y), Align2::LEFT_CENTER, &st.submode.to_uppercase(), 8.0, c32a(pal.display_text, 0.5));
            let ago = now - st.updated;
            let age = if ago < 5.0 { "LIVE".to_string() } else { format!("{:.0} S AGO", ago) };
            caps(p, pos2(r.right(), r.center().y), Align2::RIGHT_CENTER, &age, 7.5, c32a(pal.display_text, 0.4));
            ui.add(egui::Label::new(RichText::new(st.text.trim()).font(FontId::monospace(11.5)).color(c32(pal.display_text))).wrap());
        });
        ui.add_space(5.0);
    }
    let _ = FontFamily::Monospace;
}
