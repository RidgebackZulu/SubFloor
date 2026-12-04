//! The bookmarks list (K): search, tune, add, rename, regroup, annotate and delete. Drawn over the
//! right of the display.

use super::{Skin, c32, c32a, display};
use crate::bandplan::BandPlan;
use crate::bookmarks::{Bookmark, Bookmarks};
use crate::settings::Settings;
use egui::{Align, CornerRadius, Id, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

/// A bookmark being edited: its id and the text typed so far.
#[derive(Clone, Default)]
struct Edit {
    id: String,
    name: String,
    group: String,
    notes: String,
}

fn ids() -> (Id, Id, Id) {
    let base = Id::unique("bookmarks panel");
    (base.with("search"), base.with("edit"), base.with("confirm"))
}

/// Where the panel goes on the display.
pub fn rect(disp: Rect) -> Rect {
    let w = 450.0f32.min(disp.width() - 40.0);
    let h = (disp.height() - 44.0).min(620.0);
    Rect::from_min_size(pos2(disp.right() - w - 14.0, disp.top() + 30.0), vec2(w, h))
}

/// Bookmarks the VFO (named after its band, frequency and mode) and opens the new bookmark for
/// editing.
pub fn add_here(ctx: &egui::Context, s: &Settings, bookmarks: &mut Bookmarks, plan: &BandPlan) {
    let f = format!("{:.4}", s.vfo_hz / 1e6);
    let f = f.trim_end_matches('0').trim_end_matches('.');
    let name = match plan.band_at(s.region(), s.vfo_hz) {
        Some(b) => format!("{} {f} {}", b.name, s.mode.label()),
        None => format!("{f} {}", s.mode.label()),
    };
    let b = Bookmark::new(name, s.vfo_hz, s.mode, s.bandwidth_hz, None);
    let (_, edit, _) = ids();
    ctx.data_mut(|d| d.insert_temp(edit, Some(Edit { id: b.id.clone(), name: b.name.clone(), ..Default::default() })));
    bookmarks.add(b);
}

#[allow(clippy::too_many_arguments)]
pub fn panel(
    ui: &mut Ui,
    skin: &Skin,
    r: Rect,
    s: &mut Settings,
    bookmarks: &mut Bookmarks,
    plan: &BandPlan,
    open: &mut bool,
    changed: &mut bool,
) {
    let pal = &skin.pal;
    let (search_id, edit_id, confirm_id) = ids();
    // The panel takes the pointer: nothing under it tunes or zooms.
    let _ = ui.interact(r, Id::unique("bookmarks panel").with("block"), Sense::click_and_drag());
    let painter = ui.painter().clone();
    painter.rect_filled(r.expand(1.0), CornerRadius::same(9), c32a([0.0; 3], 0.35));
    painter.rect_filled(r, CornerRadius::same(8), c32a(pal.display_bottom, 0.97));
    painter.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, c32a(pal.accent, 0.55)), egui::StrokeKind::Inside);

    let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
    let mut edit: Option<Edit> = ui.data(|d| d.get_temp(edit_id)).flatten();
    let mut confirm: Option<String> = ui.data(|d| d.get_temp(confirm_id)).flatten();
    let text = c32(pal.display_text);
    let dim = c32a(pal.display_text, 0.55);
    let label_font = egui::FontId::new(10.5, egui::FontFamily::Name("label".into()));
    let mut save = false;
    let mut remove: Option<String> = None;
    let mut tune: Option<Bookmark> = None;
    let mut use_vfo: Option<String> = None;
    let mut cancel = false;

    let mut child = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(14.0, 10.0))).layout(Layout::top_down(Align::Min)));
    let ui = &mut child;
    ui.visuals_mut().override_text_color = Some(text);
    ui.visuals_mut().extreme_bg_color = c32a(pal.display_top, 0.9);
    ui.spacing_mut().item_spacing = vec2(6.0, 5.0);

    // Title, count, close.
    ui.horizontal(|ui| {
        ui.label(RichText::new("BOOKMARKS").font(label_font.clone()).color(c32(pal.accent)));
        ui.label(RichText::new(format!("{}", bookmarks.list.len())).monospace().color(dim));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new("×").size(15.0)).frame(false)).on_hover_text("close (K or Esc)").clicked() {
                *open = false;
            }
        });
    });
    ui.horizontal(|ui| {
        let add = ui.add(egui::Button::new(RichText::new("+ HERE").font(label_font.clone())).corner_radius(4));
        if add.on_hover_text(format!("bookmark {:.4} MHz {} (B)", s.vfo_hz / 1e6, s.mode.label())).clicked() {
            add_here(ui.ctx(), s, bookmarks, plan);
            edit = ui.data(|d| d.get_temp(edit_id)).flatten();
        }
        ui.add(egui::TextEdit::singleline(&mut search).hint_text("search: name, group, notes, MHz").desired_width(f32::INFINITY));
    });
    ui.add_space(2.0);

    // Bookmarks by group (ungrouped last), each by frequency.
    let mut groups: Vec<Option<String>> = bookmarks.groups().into_iter().map(Some).collect();
    groups.push(None);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let mut any = false;
        for g in &groups {
            let mut items: Vec<&Bookmark> = bookmarks
                .list
                .iter()
                .filter(|b| match (g, &b.group) {
                    (Some(g), Some(bg)) => g.eq_ignore_ascii_case(bg.trim()),
                    (None, None) => true,
                    (None, Some(bg)) => bg.trim().is_empty(),
                    _ => false,
                })
                .filter(|b| b.matches(&search))
                .collect();
            if items.is_empty() {
                continue;
            }
            any = true;
            items.sort_by(|a, b| a.frequency_hz.total_cmp(&b.frequency_hz));
            ui.add_space(3.0);
            ui.label(RichText::new(g.as_deref().unwrap_or("NO GROUP").to_uppercase()).font(label_font.clone()).color(dim));
            for b in items {
                let editing = edit.as_ref().is_some_and(|e| e.id == b.id);
                if editing {
                    let e = edit.as_mut().expect("editing");
                    egui::Frame::new().fill(c32a(pal.accent, 0.08)).corner_radius(5).inner_margin(6).show(ui, |ui| {
                        egui::Grid::new(("bookmark edit", &b.id)).num_columns(2).spacing(vec2(8.0, 5.0)).show(ui, |ui| {
                            ui.label(RichText::new("NAME").font(label_font.clone()).color(dim));
                            let name = ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(300.0));
                            if name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                save = true;
                            }
                            ui.end_row();
                            ui.label(RichText::new("GROUP").font(label_font.clone()).color(dim));
                            ui.add(egui::TextEdit::singleline(&mut e.group).hint_text("none").desired_width(300.0));
                            ui.end_row();
                            ui.label(RichText::new("NOTES").font(label_font.clone()).color(dim));
                            ui.add(egui::TextEdit::multiline(&mut e.notes).desired_rows(2).desired_width(300.0));
                            ui.end_row();
                        });
                        ui.horizontal(|ui| {
                            if ui.button("Save").clicked() {
                                save = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                            }
                            let here = ui.button("Use the VFO");
                            if here.on_hover_text(format!("{:.4} MHz {}", s.vfo_hz / 1e6, s.mode.label())).clicked() {
                                use_vfo = Some(b.id.clone());
                            }
                        });
                    });
                    continue;
                }
                let tuned = (b.frequency_hz - s.vfo_hz).abs() < 1.0 && b.mode == s.mode;
                let row = ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, c32(b.rgb()));
                    let name = RichText::new(&b.name).color(if tuned { c32(pal.accent) } else { text });
                    let resp = ui.add(egui::Label::new(name).sense(Sense::click()).truncate());
                    if resp.on_hover_text(b.notes.clone().unwrap_or_else(|| "click to tune".into())).clicked() {
                        tune = Some(b.clone());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let asking = confirm.as_deref() == Some(b.id.as_str());
                        let del = if asking { RichText::new("delete?").color(c32(pal.red)) } else { RichText::new("×").color(dim) };
                        if ui.add(egui::Button::new(del).frame(asking)).on_hover_text("delete").clicked() {
                            if asking {
                                remove = Some(b.id.clone());
                                confirm = None;
                            } else {
                                confirm = Some(b.id.clone());
                            }
                        }
                        if ui.add(egui::Button::new(RichText::new("edit").color(dim)).frame(false)).clicked() {
                            edit = Some(Edit {
                                id: b.id.clone(),
                                name: b.name.clone(),
                                group: b.group.clone().unwrap_or_default(),
                                notes: b.notes.clone().unwrap_or_default(),
                            });
                        }
                        ui.label(RichText::new(b.mode.label()).monospace().size(10.5).color(dim));
                        let f = RichText::new(format!("{:>12.4}", b.frequency_hz / 1e6)).monospace().size(11.0);
                        if ui.add(egui::Label::new(f).sense(Sense::click())).clicked() {
                            tune = Some(b.clone());
                        }
                    });
                });
                if tuned {
                    ui.painter().rect_filled(row.response.rect.expand(1.0), CornerRadius::same(3), c32a(pal.accent, 0.08));
                }
            }
        }
        if !any {
            ui.add_space(10.0);
            ui.label(
                RichText::new(if search.is_empty() { "No bookmarks yet: B bookmarks the VFO." } else { "Nothing matches." }).color(dim),
            );
        }
    });

    if let Some(p) = &bookmarks.problem {
        ui.label(RichText::new(p).size(10.5).color(c32(pal.yellow)));
    }

    if cancel {
        edit = None;
    }
    if save && let Some(e) = edit.take() {
        let group = bookmarks.normalized_group(&e.group);
        if let Some(b) = bookmarks.list.iter_mut().find(|b| b.id == e.id) {
            let name = e.name.trim();
            if !name.is_empty() {
                b.name = name.to_string();
            }
            b.group = group;
            b.notes = Some(e.notes.trim().to_string()).filter(|n| !n.is_empty());
        }
        bookmarks.save();
    }
    if let Some(id) = use_vfo
        && let Some(m) = bookmarks.list.iter_mut().find(|m| m.id == id)
    {
        m.frequency_hz = s.vfo_hz;
        m.mode = s.mode;
        m.bandwidth_hz = s.bandwidth_hz;
        bookmarks.save();
    }
    if let Some(id) = remove {
        bookmarks.remove(&id);
    }
    if let Some(b) = tune {
        display::apply_bookmark(s, &b);
        *changed = true;
    }
    ui.data_mut(|d| {
        d.insert_temp(search_id, search);
        d.insert_temp(edit_id, edit);
        d.insert_temp(confirm_id, confirm);
    });
}
