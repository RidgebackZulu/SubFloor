//! The recordings browser (O): the recordings, newest first, with playback (audio through the
//! speakers, IQ as the source); the recording settings; and the IQ transport bar shown while a
//! file plays as the source.

use super::{Skin, c32, c32a};
use crate::radio::Radio;
use crate::settings::Settings;
use egui::{Align, CornerRadius, Id, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use sf_record::{AutoTiming, FileFormat, SampleFormat, StreamKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Instant, SystemTime};

/// What the panel asks the app to do (it holds the radio only to read it).
pub enum Action {
    PlayIq(PathBuf),
    StopIq,
    PlayAudio(PathBuf),
    StopAudio,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub iq: bool,
    pub start_unix: Option<f64>,
    pub frequency_hz: Option<f64>,
    pub label: String,
    pub seconds: f64,
    pub bytes: u64,
    modified: SystemTime,
}

struct Listing {
    folder: PathBuf,
    entries: Vec<Entry>,
    scanned: Option<Instant>,
}

static LISTING: Mutex<Listing> = Mutex::new(Listing { folder: PathBuf::new(), entries: Vec::new(), scanned: None });

/// `SubFloor_20261204_201500Z_14074000Hz_USB` → (time, frequency, label).
fn parse_name(stem: &str) -> (Option<f64>, Option<f64>, String) {
    let parts: Vec<&str> = stem.split('_').collect();
    let mut start = None;
    let mut label = String::new();
    if parts.len() >= 5 && parts[0] == "SubFloor" {
        let (d, t) = (parts[1], parts[2].trim_end_matches('Z'));
        if d.len() == 8 && t.len() == 6 {
            let n = |s: &str| s.parse::<u32>().ok();
            if let (Some(y), Some(mo), Some(da), Some(h), Some(mi), Some(se)) =
                (n(&d[0..4]), n(&d[4..6]), n(&d[6..8]), n(&t[0..2]), n(&t[2..4]), n(&t[4..6]))
            {
                start = Some(sf_record::time::days_from_civil(y as i32, mo, da) as f64 * 86_400.0 + (h * 3600 + mi * 60 + se) as f64);
            }
        }
        label = parts[4..].join(" ");
    }
    (start, sf_record::names::frequency_in(stem), label)
}

fn describe(path: &Path, modified: SystemTime, bytes: u64) -> Option<Entry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let stem = name.trim_end_matches(".sigmf-data").trim_end_matches(".wav").trim_end_matches(".flac").to_string();
    let (start, freq, label) = parse_name(&stem);
    let (iq, seconds, freq) = if let Ok(info) = sf_record::reader::open_iq(path) {
        (true, info.seconds(), info.center_hz.or(freq))
    } else if let Ok(a) = sf_record::reader::AudioReader::open(path) {
        (false, a.seconds(), freq)
    } else {
        return None;
    };
    let mtime_unix = modified.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).ok();
    Some(Entry { path: path.to_path_buf(), iq, start_unix: start.or(mtime_unix), frequency_hz: freq, label, seconds, bytes, modified })
}

/// The folder's recordings, rescanned every 2 s (headers are read once per file).
fn entries(folder: &Path, force: bool) -> Vec<Entry> {
    let mut l = LISTING.lock().unwrap();
    if l.folder != folder {
        l.folder = folder.to_path_buf();
        l.entries.clear();
        l.scanned = None;
    }
    if force || l.scanned.is_none_or(|t| t.elapsed().as_secs_f32() > 2.0) {
        l.scanned = Some(Instant::now());
        let mut fresh = Vec::new();
        for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = e.path();
            let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !(name.ends_with(".wav") || name.ends_with(".flac") || name.ends_with(".sigmf-data")) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            match l.entries.iter().find(|x| x.path == path && x.modified == modified && x.bytes == meta.len()) {
                Some(known) => fresh.push(known.clone()),
                None => fresh.extend(describe(&path, modified, meta.len())),
            }
        }
        fresh.sort_by(|a, b| b.start_unix.unwrap_or(0.0).total_cmp(&a.start_unix.unwrap_or(0.0)));
        l.entries = fresh;
    }
    l.entries.clone()
}

/// `0:07`, `12:34`, `1:02:03`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1e9),
        b if b >= 1_000_000 => format!("{:.0} MB", b as f64 / 1e6),
        b => format!("{:.0} kB", b as f64 / 1e3),
    }
}

/// Choices in a row of small selectable labels; returns the one picked.
fn choices<T: Copy + PartialEq>(ui: &mut Ui, current: T, options: &[(T, &str)]) -> Option<T> {
    let mut picked = None;
    for (v, label) in options {
        if ui.selectable_label(*v == current, RichText::new(*label).size(11.0)).clicked() {
            picked = Some(*v);
        }
    }
    picked
}

#[allow(clippy::too_many_arguments)]
pub fn panel(
    ui: &mut Ui,
    skin: &Skin,
    r: Rect,
    s: &mut Settings,
    radio: &Radio,
    open: &mut bool,
    actions: &mut Vec<Action>,
    changed: &mut bool,
) {
    let pal = &skin.pal;
    let base = Id::unique("recordings panel");
    let _ = ui.interact(r, base.with("block"), Sense::click_and_drag());
    let painter = ui.painter().clone();
    painter.rect_filled(r.expand(1.0), CornerRadius::same(9), c32a([0.0; 3], 0.35));
    painter.rect_filled(r, CornerRadius::same(8), c32a(pal.display_bottom, 0.97));
    painter.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, c32a(pal.accent, 0.55)), egui::StrokeKind::Inside);
    let text = c32(pal.display_text);
    let dim = c32a(pal.display_text, 0.55);
    let label_font = egui::FontId::new(10.5, egui::FontFamily::Name("label".into()));
    let folder = s.rec_folder();
    let confirm_id = base.with("confirm");
    let mut confirm: Option<PathBuf> = ui.data(|d| d.get_temp(confirm_id)).flatten();

    let mut child = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(14.0, 10.0))).layout(Layout::top_down(Align::Min)));
    let ui = &mut child;
    ui.visuals_mut().override_text_color = Some(text);
    ui.visuals_mut().extreme_bg_color = c32a(pal.display_top, 0.9);
    ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
    let mut force = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("RECORDINGS").font(label_font.clone()).color(c32(pal.accent)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new("×").size(15.0)).frame(false)).on_hover_text("close (O or Esc)").clicked() {
                *open = false;
            }
            if ui.button(RichText::new("Open folder").size(11.0)).on_hover_text(folder.display().to_string()).clicked() {
                let _ = std::fs::create_dir_all(&folder);
                let _ = std::process::Command::new("xdg-open").arg(&folder).spawn();
            }
        });
    });
    ui.label(RichText::new(folder.display().to_string()).monospace().size(10.0).color(dim));

    // What is being recorded right now.
    for (what, st) in [("AUDIO", radio.listener.audio_rec.status()), ("IQ", radio.listener.iq_rec.status())] {
        if st.recording {
            let name = st.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let kind = if st.auto { "AUTO" } else { "REC" };
            ui.label(
                RichText::new(format!("● {kind} {what}  {}  {}  {name}", clock(st.seconds), size(st.bytes))).size(11.0).color(c32(pal.red)),
            );
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(e).size(10.5).color(c32(pal.yellow)));
        }
        if st.lost_frames > 0 {
            ui.label(
                RichText::new(format!("{what}: the disk fell behind; {} samples were lost", st.lost_frames))
                    .size(10.5)
                    .color(c32(pal.yellow)),
            );
        }
    }

    // MARK: Settings
    egui::CollapsingHeader::new(RichText::new("SETTINGS").font(label_font.clone()).color(dim)).id_salt(base.with("settings")).show(
        ui,
        |ui| {
            egui::Grid::new(base.with("grid")).num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                let fmt_label = |f: FileFormat| f.label();
                ui.label(RichText::new("AUDIO").font(label_font.clone()).color(dim));
                ui.horizontal(|ui| {
                    let opts: Vec<(FileFormat, &str)> = StreamKind::Audio.file_formats().iter().map(|f| (*f, fmt_label(*f))).collect();
                    if let Some(f) = choices(ui, s.rec_audio_format, &opts) {
                        s.rec_audio_format = f;
                        s.rec_audio_sample = StreamKind::Audio.nearest(f, s.rec_audio_sample);
                        *changed = true;
                    }
                    ui.separator();
                    let opts: Vec<(SampleFormat, &str)> =
                        StreamKind::Audio.sample_formats(s.rec_audio_format).iter().map(|f| (*f, f.label())).collect();
                    if let Some(f) = choices(ui, s.rec_audio_sample, &opts) {
                        s.rec_audio_sample = f;
                        *changed = true;
                    }
                });
                ui.end_row();
                ui.label(RichText::new("IQ").font(label_font.clone()).color(dim));
                ui.horizontal(|ui| {
                    let opts: Vec<(FileFormat, &str)> = StreamKind::Iq.file_formats().iter().map(|f| (*f, fmt_label(*f))).collect();
                    if let Some(f) = choices(ui, s.rec_iq_format, &opts) {
                        s.rec_iq_format = f;
                        s.rec_iq_sample = StreamKind::Iq.nearest(f, s.rec_iq_sample);
                        *changed = true;
                    }
                    ui.separator();
                    let opts: Vec<(SampleFormat, &str)> =
                        StreamKind::Iq.sample_formats(s.rec_iq_format).iter().map(|f| (*f, f.label())).collect();
                    if let Some(f) = choices(ui, s.rec_iq_sample, &opts) {
                        s.rec_iq_sample = f;
                        *changed = true;
                    }
                });
                ui.end_row();
                ui.label(RichText::new("PRE-ROLL").font(label_font.clone()).color(dim));
                if ui.add(egui::Slider::new(&mut s.rec_pre_roll_s, 5.0..=120.0).step_by(5.0).suffix(" s")).changed() {
                    *changed = true;
                }
                ui.end_row();
                ui.label(RichText::new("IQ MEMORY").font(label_font.clone()).color(dim));
                ui.horizontal(|ui| {
                    if let Some(mb) = choices(ui, s.rec_iq_memory_mb, &[(512, "512 MB"), (1024, "1 GB"), (2048, "2 GB"), (4096, "4 GB")]) {
                        s.rec_iq_memory_mb = mb;
                        *changed = true;
                    }
                });
                ui.end_row();
                let t = &mut s.auto_timing;
                ui.label(RichText::new("AUTO STARTS").font(label_font.clone()).color(dim));
                if ui.add(egui::Slider::new(&mut t.start_after, 0.5..=10.0).step_by(0.5).suffix(" s open")).changed() {
                    *changed = true;
                }
                ui.end_row();
                ui.label(RichText::new("AUTO STOPS").font(label_font.clone()).color(dim));
                egui::ComboBox::from_id_salt(base.with("stop")).selected_text(format!("{} s shut", t.stop_after)).show_ui(ui, |ui| {
                    for v in AutoTiming::STOP_CHOICES {
                        if ui.selectable_value(&mut t.stop_after, v, format!("{v} s")).changed() {
                            *changed = true;
                        }
                    }
                });
                ui.end_row();
                ui.label(RichText::new("KEEP GAPS").font(label_font.clone()).color(dim));
                egui::ComboBox::from_id_salt(base.with("keep")).selected_text(format!("up to {} s", t.keep_gaps_up_to)).show_ui(ui, |ui| {
                    for v in AutoTiming::KEEP_CHOICES {
                        if ui.selectable_value(&mut t.keep_gaps_up_to, v, format!("{v} s")).changed() {
                            *changed = true;
                        }
                    }
                });
                ui.end_row();
                ui.label(RichText::new("FOLDER").font(label_font.clone()).color(dim));
                let key = base.with("folder text");
                let mut typed: String = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| folder.display().to_string());
                let edit = ui.add(egui::TextEdit::singleline(&mut typed).desired_width(250.0));
                if edit.lost_focus() {
                    let t = typed.trim();
                    s.rec_folder = (!t.is_empty() && Path::new(t) != sf_record::names::default_folder()).then(|| t.to_string());
                    *changed = true;
                    force = true;
                }
                ui.data_mut(|d| d.insert_temp(key, typed));
                ui.end_row();
            });
            let pre = radio.listener.iq_rec.status().pre_roll_s;
            let snap = ui.add_enabled(
                pre >= 1.0 && !radio.listener.iq_rec.status().recording,
                egui::Button::new(format!("Save the last {pre:.0} s of IQ")),
            );
            if snap.on_hover_text("writes the IQ pre-roll to a file now").clicked() {
                radio.listener.iq_rec.start();
                radio.listener.iq_rec.stop();
                force = true;
            }
        },
    );

    // MARK: The list
    let list = entries(&folder, force);
    let playing_audio = radio.player.as_ref().map(|p| p.path.clone());
    let playing_iq = radio.playback.as_ref().map(|p| p.info.path.clone());
    let mut remove: Option<PathBuf> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if list.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new("No recordings yet. ● REC records the audio; IQ REC the IQ; AUTO records whenever the squelch opens.")
                    .color(dim),
            );
        }
        for e in &list {
            let is_playing = playing_audio.as_deref() == Some(e.path.as_path()) || playing_iq.as_deref() == Some(e.path.as_path());
            ui.horizontal(|ui| {
                let (badge, colour) = if e.iq { ("IQ", pal.yellow) } else { ("AUD", pal.accent) };
                let (b, _) = ui.allocate_exact_size(vec2(28.0, 15.0), Sense::hover());
                ui.painter().rect_filled(b, CornerRadius::same(3), c32a(colour, 0.85));
                ui.painter().text(
                    b.center(),
                    egui::Align2::CENTER_CENTER,
                    badge,
                    egui::FontId::new(8.5, egui::FontFamily::Name("label".into())),
                    c32(pal.bg),
                );
                let when = e
                    .start_unix
                    .map(|t| {
                        let u = sf_record::time::utc(t);
                        format!("{:02}-{:02} {:02}:{:02}Z", u.month, u.day, u.hour, u.minute)
                    })
                    .unwrap_or_default();
                let freq = e.frequency_hz.map(|f| format!("{:.4}", f / 1e6)).unwrap_or_else(|| "—".into());
                let name = RichText::new(format!("{when}  {freq} {}", e.label)).monospace().size(11.0);
                let name = if is_playing { name.color(c32(pal.accent)) } else { name };
                ui.add(egui::Label::new(name).truncate()).on_hover_text(e.path.display().to_string());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let asking = confirm.as_deref() == Some(e.path.as_path());
                    let del = if asking { RichText::new("delete?").color(c32(pal.red)) } else { RichText::new("×").color(dim) };
                    if ui.add(egui::Button::new(del).frame(asking)).on_hover_text("delete the file").clicked() {
                        if asking {
                            remove = Some(e.path.clone());
                            confirm = None;
                        } else {
                            confirm = Some(e.path.clone());
                        }
                    }
                    let (play, tip) = if is_playing {
                        ("■", "stop")
                    } else if e.iq {
                        ("▶", "play as the source")
                    } else {
                        ("▶", "play")
                    };
                    if ui.add(egui::Button::new(RichText::new(play).size(12.0))).on_hover_text(tip).clicked() {
                        actions.push(match (is_playing, e.iq) {
                            (true, true) => Action::StopIq,
                            (true, false) => Action::StopAudio,
                            (false, true) => Action::PlayIq(e.path.clone()),
                            (false, false) => Action::PlayAudio(e.path.clone()),
                        });
                    }
                    ui.label(RichText::new(format!("{}  {}", clock(e.seconds), size(e.bytes))).monospace().size(10.5).color(dim));
                });
            });
            // The audio player's position, clickable to seek.
            if let Some(p) = radio.player.as_ref().filter(|p| p.path == e.path) {
                let pos = p.transport.position.load(Ordering::Relaxed) as f64 / p.rate.max(1) as f64;
                if let Some(t) = seek_bar(ui, skin, base.with(("seek", &e.path)), pos, p.seconds(), ui.available_width()) {
                    p.transport.seek((t * p.rate as f64) as u64);
                }
            }
        }
    });
    if let Some(path) = remove {
        if playing_audio.as_deref() == Some(path.as_path()) {
            actions.push(Action::StopAudio);
        }
        if playing_iq.as_deref() == Some(path.as_path()) {
            actions.push(Action::StopIq);
        }
        let _ = std::fs::remove_file(&path);
        if path.extension().is_some_and(|x| x == "sigmf-data") {
            let _ = std::fs::remove_file(path.with_extension("sigmf-meta"));
        }
        entries(&folder, true);
    }
    ui.data_mut(|d| d.insert_temp(confirm_id, confirm));
}

/// A position bar with the time; returns where it was clicked or dragged to (seconds).
fn seek_bar(ui: &mut Ui, skin: &Skin, id: Id, pos: f64, total: f64, width: f32) -> Option<f64> {
    let pal = &skin.pal;
    let (r, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let bar = Rect::from_min_max(pos2(r.left() + 2.0, r.center().y - 2.0), pos2(r.right() - 96.0, r.center().y + 2.0));
    let p = ui.painter();
    p.rect_filled(bar, CornerRadius::same(2), c32a(pal.display_text, 0.15));
    let f = if total > 0.0 { (pos / total).clamp(0.0, 1.0) as f32 } else { 0.0 };
    p.rect_filled(Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * f, bar.max.y)), CornerRadius::same(2), c32(pal.accent));
    p.circle_filled(pos2(bar.left() + bar.width() * f, bar.center().y), 5.0, c32(pal.accent));
    p.text(
        pos2(r.right() - 2.0, r.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{} / {}", clock(pos), clock(total)),
        egui::FontId::monospace(10.5),
        c32a(pal.display_text, 0.8),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if (resp.clicked() || resp.dragged())
        && let Some(at) = resp.interact_pointer_pos()
    {
        return Some(((at.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * total);
    }
    None
}

/// Where the IQ transport bar goes on the display.
pub fn transport_rect(disp: Rect) -> Rect {
    Rect::from_min_size(pos2(disp.left() + 12.0, disp.bottom() - 46.0), vec2(disp.width() - 24.0, 36.0))
}

/// The transport for an IQ file playing as the source.
pub fn transport(ui: &mut Ui, skin: &Skin, r: Rect, radio: &Radio, actions: &mut Vec<Action>) {
    let Some(p) = &radio.playback else { return };
    let pal = &skin.pal;
    let t = &p.transport;
    let base = Id::unique("iq transport");
    let _ = ui.interact(r, base.with("block"), Sense::click_and_drag());
    let painter = ui.painter().clone();
    painter.rect_filled(r, CornerRadius::same(7), c32a(pal.display_bottom, 0.94));
    painter.rect_stroke(r, CornerRadius::same(7), Stroke::new(1.0, c32a(pal.yellow, 0.6)), egui::StrokeKind::Inside);
    let mut child = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 4.0))).layout(Layout::left_to_right(Align::Center)));
    let ui = &mut child;
    ui.visuals_mut().override_text_color = Some(c32(pal.display_text));
    let paused = t.paused.load(Ordering::Relaxed) || t.ended.load(Ordering::Relaxed);
    if ui.add(egui::Button::new(RichText::new(if paused { "▶" } else { "❚❚" }).size(13.0))).on_hover_text("play / pause").clicked() {
        if t.ended.load(Ordering::Relaxed) {
            t.seek(0);
            t.paused.store(false, Ordering::Relaxed);
        } else {
            t.paused.store(!paused, Ordering::Relaxed);
        }
    }
    if ui.add(egui::Button::new(RichText::new("■").size(13.0))).on_hover_text("stop: back to the radio").clicked() {
        actions.push(Action::StopIq);
    }
    let looping = t.looping.load(Ordering::Relaxed);
    if ui.selectable_label(looping, RichText::new("LOOP").size(11.0)).clicked() {
        t.looping.store(!looping, Ordering::Relaxed);
    }
    let speed = t.speed.get();
    let label = match speed {
        v if v < 0.75 => "½×".to_string(),
        v => format!("{v:.0}×"),
    };
    if ui.button(RichText::new(label).size(11.0)).on_hover_text("speed").clicked() {
        let next = match speed {
            v if v < 0.75 => 1.0,
            v if v < 1.5 => 2.0,
            v if v < 3.0 => 4.0,
            _ => 0.5,
        };
        t.speed.set(next);
    }
    let name = p.info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    ui.label(RichText::new(name).monospace().size(10.5).color(c32a(pal.display_text, 0.7)))
        .on_hover_text(p.info.path.display().to_string());
    let pos = t.position.load(Ordering::Relaxed) as f64 / p.info.rate;
    let w = ui.available_width();
    if let Some(at) = seek_bar(ui, skin, base.with("seek"), pos, p.info.seconds(), w) {
        t.seek((at * p.info.rate) as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_tell_time_frequency_and_mode() {
        let (t, f, l) = parse_name("SubFloor_20261204_201500Z_14074000Hz_USB");
        let want = sf_record::time::days_from_civil(2026, 12, 4) as f64 * 86_400.0 + 20.0 * 3600.0 + 15.0 * 60.0;
        assert_eq!((t, f, l.as_str()), (Some(want), Some(14_074_000.0), "USB"));
        assert_eq!(parse_name("SubFloor_20261204_201500Z_14074000Hz_IQ_part2").2, "IQ part2");
        assert_eq!(clock(3725.0), "1:02:05");
    }
}
