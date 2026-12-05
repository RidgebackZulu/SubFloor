//! The LIST tab (K): the bookmarks, by group, to search, tune, add, rename, regroup, annotate and
//! delete.

use super::controls::{ButtonStyle, button, section};
use super::side::{self, caps, chip};
use super::{Skin, c32, c32a, display};
use crate::bandplan::BandPlan;
use crate::bookmarks::{Bookmark, Bookmarks};
use crate::settings::Settings;
use egui::{Align2, CornerRadius, FontId, Id, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use std::collections::BTreeSet;

/// A bookmark being edited: its id and the text typed so far.
#[derive(Clone, Default)]
struct Edit {
    id: String,
    name: String,
    group: String,
    notes: String,
}

/// Set when the editor has just opened: it scrolls into view and takes the keyboard.
fn opened_id() -> Id {
    Id::unique("bookmarks panel").with("opened")
}

fn ids() -> (Id, Id, Id) {
    let base = Id::unique("bookmarks panel");
    (base.with("search"), base.with("edit"), base.with("confirm"))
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
    ctx.data_mut(|d| {
        d.insert_temp(edit, Some(Edit { id: b.id.clone(), name: b.name.clone(), ..Default::default() }));
        d.insert_temp(opened_id(), true);
    });
    bookmarks.add(b);
}

/// What a row asked for.
enum RowAction {
    Tune,
    Edit,
    AskDelete,
    Delete,
}

pub fn tab(ui: &mut Ui, skin: &mut Skin, area: Rect, s: &mut Settings, bookmarks: &mut Bookmarks, plan: &BandPlan, changed: &mut bool) {
    let pal = skin.pal.clone();
    let (search_id, edit_id, confirm_id) = ids();
    let collapsed_id = Id::unique("bookmarks panel").with("collapsed");
    let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
    let mut edit: Option<Edit> = ui.data(|d| d.get_temp(edit_id)).flatten();
    let mut confirm: Option<String> = ui.data(|d| d.get_temp(confirm_id)).flatten();
    let mut collapsed: BTreeSet<String> = ui.data(|d| d.get_temp(collapsed_id)).unwrap_or_default();
    let mut save = false;
    let mut remove: Option<String> = None;
    let mut tune: Option<Bookmark> = None;
    let mut use_vfo: Option<String> = None;
    let mut cancel = false;

    section(ui, skin, area, "BOOKMARKS");
    let x0 = area.left() + 12.0;
    let x1 = area.right() - 12.0;
    let mut y = area.top() + 18.0;

    // Search, and a bookmark for the VFO.
    let here = Rect::from_min_size(pos2(x1 - 86.0, y), vec2(86.0, 28.0));
    let find = Rect::from_min_max(pos2(x0, y), pos2(here.left() - 8.0, y + 28.0));
    side::field(ui, skin, find, search_id, &mut search, "search name, group, notes, MHz");
    let tip = format!("bookmark {:.4} MHz {} (B)", s.vfo_hz / 1e6, s.mode.label());
    if button(ui, skin, Id::unique("bm here"), here, "+ HERE", false, ButtonStyle::Led).on_hover_text(tip).clicked() {
        add_here(ui.ctx(), s, bookmarks, plan);
        edit = ui.data(|d| d.get_temp(edit_id)).flatten();
        search.clear();
    }
    y = here.bottom() + 10.0;

    // The footer: a count, any problem with the file, and the flags switch.
    let foot = Rect::from_min_max(pos2(x0, area.bottom() - 12.0 - 26.0), pos2(x1, area.bottom() - 12.0));
    let list_r = Rect::from_min_max(pos2(x0, y), pos2(x1, foot.top() - 10.0));

    // Bookmarks by group (ungrouped last), each by frequency.
    let mut groups: Vec<Option<String>> = bookmarks.groups().into_iter().map(Some).collect();
    groups.push(None);
    let mut g = side::glass(ui, skin, list_r);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut g, |ui| {
        let mut any = false;
        for grp in &groups {
            let mut items: Vec<&Bookmark> = bookmarks
                .list
                .iter()
                .filter(|b| match (grp, &b.group) {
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
            let name = grp.as_deref().unwrap_or("NO GROUP").to_uppercase();
            // Searching shows every match, whatever is folded.
            let folded = search.is_empty() && collapsed.contains(&name);
            if group_header(ui, &pal, &name, items.len(), folded) {
                if folded {
                    collapsed.remove(&name);
                } else {
                    collapsed.insert(name.clone());
                }
            }
            if folded {
                continue;
            }
            for b in items {
                if let Some(e) = edit.as_mut().filter(|e| e.id == b.id) {
                    editor(ui, &pal, s, b, e, &mut save, &mut cancel, &mut use_vfo);
                    continue;
                }
                let tuned = (b.frequency_hz - s.vfo_hz).abs() < 1.0 && b.mode == s.mode;
                let asking = confirm.as_deref() == Some(b.id.as_str());
                match row(ui, &pal, b, tuned, asking) {
                    Some(RowAction::Tune) => tune = Some(b.clone()),
                    Some(RowAction::Edit) => {
                        ui.data_mut(|d| d.insert_temp(opened_id(), true));
                        edit = Some(Edit {
                            id: b.id.clone(),
                            name: b.name.clone(),
                            group: b.group.clone().unwrap_or_default(),
                            notes: b.notes.clone().unwrap_or_default(),
                        })
                    }
                    Some(RowAction::AskDelete) => confirm = Some(b.id.clone()),
                    Some(RowAction::Delete) => {
                        remove = Some(b.id.clone());
                        confirm = None;
                    }
                    None => {}
                }
            }
            ui.add_space(4.0);
        }
        if !any {
            if search.is_empty() {
                side::empty(ui, &pal, "NO BOOKMARKS YET", "Press B, or + HERE, to bookmark the VFO.");
            } else {
                side::empty(ui, &pal, "NOTHING MATCHES", "Try part of a name, a group, or a frequency in MHz.");
            }
        }
    });

    // Footer.
    let p = ui.painter().clone();
    let flags = Rect::from_min_size(pos2(foot.right() - 86.0, foot.top()), vec2(86.0, foot.height()));
    if button(ui, skin, Id::unique("bm flags"), flags, "FLAGS", s.show_bookmarks, ButtonStyle::Led)
        .on_hover_text("bookmark flags on the spectrum")
        .clicked()
    {
        s.show_bookmarks = !s.show_bookmarks;
        *changed = true;
    }
    match &bookmarks.problem {
        Some(problem) => {
            let galley = p.layout(problem.clone(), FontId::proportional(10.0), c32(pal.yellow), flags.left() - foot.left() - 10.0);
            p.galley(pos2(foot.left(), foot.center().y - galley.size().y / 2.0), galley, c32(pal.yellow));
        }
        None => {
            let n = bookmarks.list.len();
            let groups = groups.len() - 1;
            let text = format!("{n} BOOKMARK{}  ·  {groups} GROUP{}", if n == 1 { "" } else { "S" }, if groups == 1 { "" } else { "S" });
            skin.silk(&p, pos2(foot.left(), foot.center().y), Align2::LEFT_CENTER, &text, 8.5, skin.dim());
        }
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
        d.insert_temp(collapsed_id, collapsed);
    });
}

/// A group's heading: a disclosure triangle, the name, the count, and a hairline. Returns whether
/// it was clicked (to fold or unfold the group).
fn group_header(ui: &mut Ui, pal: &super::Palette, name: &str, count: usize, folded: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    let p = ui.painter();
    let hover = resp.hovered();
    let col = if hover { c32(pal.accent) } else { c32a(pal.display_text, 0.55) };
    let c = pos2(r.left() + 6.0, r.center().y);
    let tri = if folded {
        vec![c + vec2(-2.5, -4.0), c + vec2(3.5, 0.0), c + vec2(-2.5, 4.0)]
    } else {
        vec![c + vec2(-4.0, -2.5), c + vec2(4.0, -2.5), c + vec2(0.0, 3.5)]
    };
    p.add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
    let t = caps(p, pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, name, 8.5, col);
    let n = caps(p, pos2(t.right() + 7.0, r.center().y), Align2::LEFT_CENTER, &count.to_string(), 8.5, c32a(pal.display_text, 0.35));
    p.hline(n.right() + 8.0..=r.right() - 2.0, r.center().y, Stroke::new(1.0, c32a(pal.display_text, 0.10)));
    if hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(if folded { "show this group" } else { "fold this group" }).clicked()
}

/// One bookmark: its colour, name, frequency and mode. Click to tune; EDIT and × appear on hover.
fn row(ui: &mut Ui, pal: &super::Palette, b: &Bookmark, tuned: bool, asking: bool) -> Option<RowAction> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let hover = ui.rect_contains_pointer(r);
    let p = ui.painter().clone();
    if tuned {
        p.rect_filled(r, CornerRadius::same(4), c32a(pal.accent, 0.16));
        p.rect_filled(Rect::from_min_size(r.min + vec2(0.0, 4.0), vec2(2.0, r.height() - 8.0)), CornerRadius::same(1), c32(pal.accent));
    } else if hover {
        p.rect_filled(r, CornerRadius::same(4), c32a(pal.display_text, 0.06));
    }
    p.circle_filled(pos2(r.left() + 10.0, r.center().y), 4.0, c32(b.rgb()));
    // Right to left: mode, frequency, then (on hover) the row's buttons.
    let mode_r = caps(&p, pos2(r.right() - 4.0, r.center().y), Align2::RIGHT_CENTER, b.mode.label(), 8.0, c32a(pal.display_text, 0.5));
    let f_col = if tuned { c32(pal.accent) } else { c32a(pal.display_text, 0.85) };
    let f_r = p.text(
        pos2(r.right() - 44.0, r.center().y),
        Align2::RIGHT_CENTER,
        format!("{:.4}", b.frequency_hz / 1e6),
        FontId::monospace(11.0),
        f_col,
    );
    let _ = mode_r;
    let mut name_right = f_r.left() - 8.0;
    let mut action = None;
    if hover || asking {
        let del_w = if asking { 58.0 } else { 20.0 };
        let del = Rect::from_min_size(pos2(f_r.left() - 6.0 - del_w, r.top() + 3.0), vec2(del_w, r.height() - 6.0));
        let (txt, col) = if asking { ("DELETE?", c32(pal.red)) } else { ("×", c32a(pal.display_text, 0.6)) };
        if chip(ui, del, Id::unique(("bm del", &b.id)), txt, col, pal).on_hover_text("delete").clicked() {
            action = Some(if asking { RowAction::Delete } else { RowAction::AskDelete });
        }
        let ed = Rect::from_min_size(pos2(del.left() - 40.0, del.top()), vec2(36.0, del.height()));
        if chip(ui, ed, Id::unique(("bm edit", &b.id)), "EDIT", c32a(pal.display_text, 0.6), pal)
            .on_hover_text("rename, regroup, add notes")
            .clicked()
        {
            action = Some(RowAction::Edit);
        }
        name_right = ed.left() - 6.0;
    }
    let name_col = if tuned { c32(pal.accent) } else { c32(pal.display_text) };
    let galley = p.layout_no_wrap(b.name.clone(), FontId::proportional(12.5), name_col);
    let clip = Rect::from_min_max(pos2(r.left() + 20.0, r.top()), pos2(name_right, r.bottom()));
    let fade = galley.size().x > clip.width();
    p.with_clip_rect(clip).galley(pos2(clip.left(), r.center().y - galley.size().y / 2.0), galley, name_col);
    if fade {
        p.text(pos2(clip.right(), r.center().y), Align2::RIGHT_CENTER, "…", FontId::proportional(12.5), name_col);
    }
    if action.is_none() {
        if resp.double_clicked() {
            action = Some(RowAction::Edit);
        } else if resp.clicked() {
            action = Some(RowAction::Tune);
        }
    }
    if hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let tip = match &b.notes {
        Some(n) => format!("{}\n{n}\n\nclick to tune · double-click to edit", b.name),
        None => format!("{}\n\nclick to tune · double-click to edit", b.name),
    };
    resp.on_hover_text(tip);
    action
}

/// The editor a bookmark opens into: name, group, notes.
#[allow(clippy::too_many_arguments)]
fn editor(
    ui: &mut Ui,
    pal: &super::Palette,
    s: &Settings,
    b: &Bookmark,
    e: &mut Edit,
    save: &mut bool,
    cancel: &mut bool,
    use_vfo: &mut Option<String>,
) {
    let dim = c32a(pal.display_text, 0.55);
    egui::Frame::new()
        .fill(c32a(pal.accent, 0.07))
        .stroke(Stroke::new(1.0, c32a(pal.accent, 0.45)))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 7))
        .show(ui, |ui| {
            let opened = ui.data_mut(|d| d.remove_temp::<bool>(opened_id())).unwrap_or(false);
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            let field_w = ui.available_width() - 56.0;
            egui::Grid::new(("bookmark edit", &b.id)).num_columns(2).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                let label = |ui: &mut Ui, t: &str| {
                    ui.label(RichText::new(t).font(FontId::new(8.5, egui::FontFamily::Name("label".into()))).color(dim));
                };
                label(ui, "NAME");
                let name = ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(field_w).margin(vec2(6.0, 3.0)));
                if opened {
                    name.request_focus();
                    name.scroll_to_me(Some(egui::Align::Center));
                }
                if name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    *save = true;
                }
                ui.end_row();
                label(ui, "GROUP");
                ui.add(egui::TextEdit::singleline(&mut e.group).hint_text("none").desired_width(field_w).margin(vec2(6.0, 3.0)));
                ui.end_row();
                label(ui, "NOTES");
                ui.add(egui::TextEdit::multiline(&mut e.notes).desired_rows(2).desired_width(field_w).margin(vec2(6.0, 3.0)));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                let at = |ui: &mut Ui, w: f32| ui.allocate_exact_size(vec2(w, 20.0), Sense::hover()).0;
                let r = at(ui, 52.0);
                if chip(ui, r, Id::unique(("bm save", &b.id)), "SAVE", c32(pal.accent), pal).clicked() {
                    *save = true;
                }
                let r = at(ui, 62.0);
                if chip(ui, r, Id::unique(("bm cancel", &b.id)), "CANCEL", dim, pal).clicked() {
                    *cancel = true;
                }
                let r = at(ui, 70.0);
                let tip = format!("move it to {:.4} MHz {}", s.vfo_hz / 1e6, s.mode.label());
                if chip(ui, r, Id::unique(("bm vfo", &b.id)), "USE VFO", dim, pal).on_hover_text(tip).clicked() {
                    *use_vfo = Some(b.id.clone());
                }
            });
        });
    ui.add_space(3.0);
}
