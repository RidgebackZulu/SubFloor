//! The side panel: a row of tabs cut into the faceplate, and the tab that is open. RADIO holds the
//! RSP's front end and sampling; DISPLAY the spectrum and waterfall; LIST the bookmarks; REC
//! recording and the recordings; DECODE the digital-mode decoder. Each tab keeps its own settings.
//!
//! Lists sit behind glass (a recessed well), drawn with egui's widgets restyled to match.

use super::controls::{self, ButtonStyle, button, lamp};
use super::{Palette, Skin, bookmarks, c32, c32a, decoder, panel, recordings};
use crate::bandplan::BandPlan;
use crate::bookmarks::Bookmarks;
use crate::radio::Radio;
use crate::settings::{Settings, SideTab};
use egui::{
    Align, Align2, CornerRadius, FontFamily, FontId, Id, Layout, Pos2, Rect, Response, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};

/// What the side panel needs besides the settings and the radio.
pub struct Extras<'a> {
    pub bookmarks: &'a mut Bookmarks,
    pub plan: &'a BandPlan,
    /// A problem to show on the REC tab (a file that would not play).
    pub notice: Option<&'a str>,
    pub actions: &'a mut Vec<recordings::Action>,
    pub links: Links<'a>,
    pub scanner: &'a mut crate::scanner::Scanner,
}

/// The links to other programs, for the RADIO tab.
pub struct Links<'a> {
    /// The rigctl server's state (None while it is off).
    pub rig: Option<crate::rigctl::ServerStatus>,
    /// The sound server's outputs.
    pub sinks: &'a [sf_audio::sinks::Sink],
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    skin: &mut Skin,
    rect: Rect,
    s: &mut Settings,
    radio: &Radio,
    x: Extras,
    changed: &mut bool,
    colormap_changed: &mut bool,
) {
    panel::faceplate(skin, rect, 23);
    // Nothing under the panel takes the pointer (the display's drags stop at its edge).
    let _ = ui.interact(rect, Id::unique("side panel"), Sense::hover());
    let pad = 14.0;
    let bar = Rect::from_min_size(pos2(rect.left() + pad, rect.top() + 16.0), vec2(rect.width() - 2.0 * pad, 38.0));
    tabs(ui, skin, bar, s, radio, &x.scanner.state, changed);
    let area = Rect::from_min_max(pos2(bar.left(), bar.bottom() + 20.0), pos2(bar.right(), rect.bottom() - 14.0));
    match s.side_tab {
        SideTab::Radio => panel::radio_tab(ui, skin, area, s, radio, &x.links, changed),
        SideTab::Display => panel::display_tab(ui, skin, area, s, changed, colormap_changed),
        SideTab::List => bookmarks::tab(ui, skin, area, s, x.bookmarks, x.plan, changed),
        SideTab::Scan => {
            let open = radio.listener.squelch_open.load(std::sync::atomic::Ordering::Relaxed);
            super::scan::tab(ui, skin, area, s, x.bookmarks, x.scanner, open, changed)
        }
        SideTab::Rec => recordings::tab(ui, skin, area, s, radio, x.notice, x.actions, changed),
        SideTab::Decode => decoder::tab(ui, skin, area, s, radio, changed),
    }
}

/// The tabs: lit caps in a recessed track, each with a lamp for what it has going on.
fn tabs(ui: &Ui, skin: &mut Skin, bar: Rect, s: &mut Settings, radio: &Radio, scan: &crate::scanner::State, changed: &mut bool) {
    controls::well(skin, bar, 8.0, 5.0);
    let inner = bar.shrink(4.0);
    let gap = 3.0;
    let n = SideTab::ALL.len() as f32;
    let tw = (inner.width() - gap * (n - 1.0)) / n;
    let recording = radio.listener.audio_rec.status().recording || radio.listener.iq_rec.status().recording;
    for (i, tab) in SideTab::ALL.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner.left() + i as f32 * (tw + gap), inner.top()), vec2(tw, inner.height()));
        let on = s.side_tab == tab;
        let tip = match tab {
            SideTab::Radio => "the RSP: front end, sampling, device",
            SideTab::Display => "the spectrum and waterfall, and their overlays",
            SideTab::List => "bookmarks (K)",
            SideTab::Scan => "the scanner (S starts and stops it)",
            SideTab::Rec => "recording, and the recordings (O)",
            SideTab::Decode => "the digital-mode decoder (D)",
        };
        if button(ui, skin, Id::unique(("side tab", i)), r, tab.label(), on, ButtonStyle::Lit).on_hover_text(tip).clicked() && !on {
            s.side_tab = tab;
            *changed = true;
        }
        let activity = match tab {
            SideTab::Radio if radio.overloaded() => Some(skin.pal.red),
            SideTab::Rec if recording => Some(skin.pal.red),
            SideTab::Rec if s.auto_record => Some(skin.pal.yellow),
            SideTab::Decode if s.decoder.is_some() => Some(skin.pal.green),
            SideTab::Scan => match scan {
                crate::scanner::State::Off => None,
                crate::scanner::State::Stopped { .. } => Some(skin.pal.green),
                crate::scanner::State::Listening { .. } => Some(skin.pal.accent),
                _ => Some(skin.pal.yellow),
            },
            _ => None,
        };
        if let Some(c) = activity {
            lamp(skin, pos2(r.right() - 7.0, r.top() + 7.0), 2.8, 1.0, c);
        }
    }
}

// MARK: Glass

/// Restyles egui's widgets for the glass: light text, the accent for selection and focus, quiet
/// frames, thin scroll bars.
pub fn glass_style(ui: &mut Ui, pal: &Palette) {
    let text = c32(pal.display_text);
    let accent = pal.accent;
    let v = ui.visuals_mut();
    v.override_text_color = Some(text);
    v.extreme_bg_color = c32a([0.0; 3], 0.28);
    v.faint_bg_color = c32a(pal.display_text, 0.04);
    v.selection.bg_fill = c32a(accent, 0.35);
    v.selection.stroke = Stroke::new(1.0, c32(accent));
    v.text_cursor.stroke = Stroke::new(1.5, c32(accent));
    v.hyperlink_color = c32(accent);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c32a(pal.display_text, 0.12));
    w.noninteractive.fg_stroke = Stroke::new(1.0, text);
    w.inactive.bg_fill = c32a(pal.display_text, 0.22);
    w.inactive.weak_bg_fill = c32a(pal.display_text, 0.07);
    w.inactive.bg_stroke = Stroke::new(1.0, c32a(pal.display_text, 0.10));
    w.inactive.fg_stroke = Stroke::new(1.0, text);
    w.hovered.bg_fill = c32a(accent, 0.6);
    w.hovered.weak_bg_fill = c32a(accent, 0.16);
    w.hovered.bg_stroke = Stroke::new(1.0, c32a(accent, 0.6));
    w.hovered.fg_stroke = Stroke::new(1.0, c32(accent));
    w.active.bg_fill = c32(accent);
    w.active.weak_bg_fill = c32a(accent, 0.28);
    w.active.bg_stroke = Stroke::new(1.0, c32(accent));
    w.active.fg_stroke = Stroke::new(1.0, c32(accent));
    w.open = w.active;
    for x in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        x.corner_radius = CornerRadius::same(4);
        x.expansion = 0.0;
    }
    let sp = ui.spacing_mut();
    sp.item_spacing = vec2(6.0, 3.0);
    sp.button_padding = vec2(7.0, 2.0);
    sp.scroll = egui::style::ScrollStyle::thin();
}

/// A recessed glass window, with a child `Ui` inside it (clipped to it) for its contents.
pub fn glass(ui: &mut Ui, skin: &mut Skin, rect: Rect) -> Ui {
    controls::well(skin, rect, 7.0, 7.0);
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 7.0))).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(rect.shrink(2.0));
    glass_style(&mut child, &skin.pal);
    child
}

/// A one-line text field behind glass, with a hint while empty and a clear button once typed in.
pub fn field(ui: &mut Ui, skin: &mut Skin, rect: Rect, id: Id, text: &mut String, hint: &str) -> Response {
    controls::well(skin, rect, 6.0, 4.0);
    let pal = skin.pal.clone();
    let clear = Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y), vec2(18.0, 18.0));
    let edit_r = Rect::from_min_max(
        pos2(rect.left() + 9.0, rect.top()),
        pos2(if text.is_empty() { rect.right() - 6.0 } else { clear.left() - 2.0 }, rect.bottom()),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(edit_r).layout(Layout::left_to_right(Align::Center)));
    glass_style(&mut child, &pal);
    let resp = child.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(RichText::new(hint).color(c32a(pal.display_text, 0.38)))
            .frame(egui::Frame::NONE)
            .desired_width(f32::INFINITY)
            .font(FontId::monospace(11.0)),
    );
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            CornerRadius::same(7),
            Stroke::new(1.0, c32a(pal.accent, 0.7)),
            egui::StrokeKind::Outside,
        );
    }
    if !text.is_empty() {
        let c = ui.interact(clear, id.with("clear"), Sense::click());
        let col = if c.hovered() { c32(pal.accent) } else { c32a(pal.display_text, 0.5) };
        ui.painter().text(clear.center(), Align2::CENTER_CENTER, "×", FontId::proportional(14.0), col);
        if c.on_hover_text("clear").clicked() {
            text.clear();
        }
    }
    resp
}

/// A row of LED buttons choosing one of `options`; returns the one pressed.
pub fn choice_row<T: Copy + PartialEq>(ui: &Ui, skin: &mut Skin, id: Id, rect: Rect, current: T, options: &[(T, &str)]) -> Option<T> {
    let gap = 5.0;
    let n = options.len().max(1) as f32;
    let bw = (rect.width() - gap * (n - 1.0)) / n;
    let mut picked = None;
    for (i, (v, label)) in options.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (bw + gap), rect.top()), vec2(bw, rect.height()));
        if button(ui, skin, id.with(i), r, label, *v == current, ButtonStyle::Led).clicked() {
            picked = Some(*v);
        }
    }
    picked
}

/// Small capitals in the label face, for the glass (no engraving).
pub fn caps(painter: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, size: f32, color: egui::Color32) -> Rect {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: FontId::new(size, FontFamily::Name("label".into())),
            color,
            extra_letter_spacing: size * 0.08,
            ..Default::default()
        },
    );
    let galley = painter.layout_job(job);
    let r = anchor.anchor_size(pos, galley.size());
    painter.galley(r.min, galley, color);
    r
}

/// A small text button for rows on the glass: no frame until hovered.
pub fn chip(ui: &Ui, rect: Rect, id: Id, text: &str, color: egui::Color32, pal: &Palette) -> Response {
    let r = ui.interact(rect, id, Sense::click());
    let p = ui.painter();
    if r.hovered() {
        p.rect_filled(rect, CornerRadius::same(4), c32a(pal.accent, 0.18));
        p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, c32a(pal.accent, 0.55)), egui::StrokeKind::Inside);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if r.hovered() { c32(pal.accent) } else { color };
    if text.chars().all(|c| c.is_ascii_uppercase() || c == ' ' || c == '?' || c == '+') {
        caps(p, rect.center(), Align2::CENTER_CENTER, text, 8.5, col);
    } else {
        p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), col);
    }
    r
}

/// Text for an empty list: a headline and a hint, centred in the glass.
pub fn empty(ui: &mut Ui, pal: &Palette, headline: &str, hint: &str) {
    ui.add_space(ui.available_height() * 0.32);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(headline).font(FontId::new(11.0, FontFamily::Name("label".into()))).color(c32a(pal.display_text, 0.7)));
        ui.add_space(4.0);
        ui.label(RichText::new(hint).size(11.0).color(c32a(pal.display_text, 0.45)));
    });
}
