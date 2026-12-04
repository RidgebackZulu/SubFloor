//! The decoder panel (D): the mode (off, CW, PSK31, FT8, WSPR), and what has been decoded. FT8 and
//! WSPR list each slot's messages, newest first, with a filter; CW and PSK31 show each signal's text.

use super::{Skin, c32, c32a};
use crate::radio::Radio;
use crate::settings::{Mode, Settings};
use egui::{Align, CornerRadius, Id, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, vec2};
use sf_modem::ModeId;

/// Where a mode is used, for the hint under the mode buttons.
fn hint(mode: ModeId) -> &'static str {
    match mode {
        ModeId::Ft8 => "USB on the FT8 frequency (14.074, 7.074, 10.136, 18.100, 21.074, 28.074 MHz…)",
        ModeId::Wspr => "USB on the WSPR dial (14.0956, 7.0386, 10.1387 MHz…); slots on even minutes",
        ModeId::Cw => "CW mode near the signals: each one found in the box gets a decoder",
        ModeId::Psk31 => "USB near 14.070 or 7.040 MHz: each signal found in the box gets a decoder",
        ModeId::Rtty => "",
    }
}

#[allow(clippy::too_many_arguments)]
pub fn panel(ui: &mut Ui, skin: &Skin, r: Rect, s: &mut Settings, radio: &Radio, open: &mut bool, changed: &mut bool) {
    let pal = &skin.pal;
    let base = Id::unique("decoder panel");
    let _ = ui.interact(r, base.with("block"), Sense::click_and_drag());
    let painter = ui.painter().clone();
    painter.rect_filled(r.expand(1.0), CornerRadius::same(9), c32a([0.0; 3], 0.35));
    painter.rect_filled(r, CornerRadius::same(8), c32a(pal.display_bottom, 0.97));
    painter.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, c32a(pal.accent, 0.55)), egui::StrokeKind::Inside);
    let text = c32(pal.display_text);
    let dim = c32a(pal.display_text, 0.55);
    let label_font = egui::FontId::new(10.5, egui::FontFamily::Name("label".into()));
    let filter_id = base.with("filter");
    let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();

    let mut child = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(14.0, 10.0))).layout(Layout::top_down(Align::Min)));
    let ui = &mut child;
    ui.visuals_mut().override_text_color = Some(text);
    ui.visuals_mut().extreme_bg_color = c32a(pal.display_top, 0.9);
    ui.spacing_mut().item_spacing = vec2(6.0, 5.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("DECODER").font(label_font.clone()).color(c32(pal.accent)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new("×").size(15.0)).frame(false)).on_hover_text("close (D or Esc)").clicked() {
                *open = false;
            }
        });
    });
    ui.horizontal(|ui| {
        if ui.selectable_label(s.decoder.is_none(), RichText::new("OFF").font(label_font.clone())).clicked() {
            s.decoder = None;
            *changed = true;
        }
        for m in [ModeId::Ft8, ModeId::Wspr, ModeId::Cw, ModeId::Psk31] {
            if ui.selectable_label(s.decoder == Some(m), RichText::new(m.label()).font(label_font.clone())).clicked() {
                s.decoder = Some(m);
                // FT8, WSPR and PSK31 are heard on USB.
                if m != ModeId::Cw && s.mode != Mode::Usb && s.mode != Mode::Cw {
                    s.mode = Mode::Usb;
                    s.bandwidth_hz = Mode::Usb.default_bandwidth();
                }
                *changed = true;
            }
        }
    });
    let Some(mode) = s.decoder else {
        ui.add_space(6.0);
        ui.label(RichText::new("Pick a mode. The decoder reads 300–3300 Hz above the VFO (in CW mode, above the VFO less the pitch), whatever you are listening to.").color(dim));
        ui.label(RichText::new("Every decode is also written to ~/.local/share/subfloor/decodes.log.").size(10.5).color(dim));
        return;
    };
    ui.label(RichText::new(hint(mode)).size(10.5).color(dim));
    let view = radio.modem.view.lock().unwrap();
    // Status: the slot clock, or the signals followed.
    let now = sf_record::time::now();
    let status = if mode.is_slot_mode() {
        let next = view.next_slot.map(|t| t + mode.slot_seconds() - now).filter(|v| *v > 0.0);
        let mut st = match next {
            Some(sec) => format!("listening · next decode in {sec:.0} s"),
            None => "waiting for a whole slot".into(),
        };
        if let Some((start, n)) = view.last_slot {
            let u = sf_record::time::utc(start);
            st.push_str(&format!("  ·  {:02}:{:02}:{:02}Z: {n} decoded", u.hour, u.minute, u.second));
        }
        if view.skipped > 0 {
            st.push_str(&format!("  ·  {} skipped (gaps)", view.skipped));
        }
        st
    } else {
        let decoding = view.tracks.iter().filter(|t| t.3).count();
        format!("{} signals in the box, {decoding} being decoded", view.tracks.len())
    };
    ui.label(RichText::new(status).monospace().size(10.5).color(c32(pal.accent)));

    if mode.is_slot_mode() {
        ui.add(egui::TextEdit::singleline(&mut filter).hint_text("filter: call, grid, CQ…").desired_width(f32::INFINITY));
        let words: Vec<String> = filter.to_uppercase().split_whitespace().map(String::from).collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut last_slot = f64::NAN;
            let mut shown = 0;
            for h in view.heard.iter().rev().filter(|h| h.decode.mode == mode) {
                if !words.iter().all(|w| h.decode.message.contains(w.as_str())) {
                    continue;
                }
                if h.decode.slot_start != last_slot {
                    last_slot = h.decode.slot_start;
                    let u = sf_record::time::utc(last_slot);
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("{:02}:{:02}:{:02}Z  ·  {:.4} MHz", u.hour, u.minute, u.second, h.dial_hz / 1e6))
                            .font(label_font.clone())
                            .color(dim),
                    );
                }
                let d = &h.decode;
                let cq = d.message.starts_with("CQ ");
                let line =
                    RichText::new(format!("{:>+4.0} dB {:>+4.1} s {:>5.0} Hz  {}", d.snr_db, d.time_offset, d.frequency_hz, d.message))
                        .monospace()
                        .size(11.0);
                ui.label(if cq { line.color(c32(pal.green)) } else { line });
                shown += 1;
                if shown >= 300 {
                    break;
                }
            }
            if shown == 0 {
                ui.label(RichText::new("Nothing decoded yet.").color(dim));
            }
        });
    } else {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut streams = view.streams.clone();
            streams.sort_by(|a, b| a.rf_hz.total_cmp(&b.rf_hz));
            if streams.is_empty() {
                ui.label(RichText::new("No text yet. Signals show as markers on the spectrum while they are followed.").color(dim));
            }
            for st in streams {
                ui.label(
                    RichText::new(format!("{:.4} MHz  ·  {}", st.rf_hz / 1e6, st.submode)).font(label_font.clone()).color(c32(pal.accent)),
                );
                ui.add(egui::Label::new(RichText::new(st.text.trim()).monospace().size(11.5)).wrap());
                ui.add_space(4.0);
            }
        });
    }
    drop(view);
    ui.data_mut(|d| d.insert_temp(filter_id, filter));
}
