//! The REC tab (O): recording (audio, IQ, automatic), its settings, and the recordings, newest
//! first, with playback (audio through the speakers, IQ as the source). Also the IQ transport bar
//! shown on the display while a file plays as the source.

use super::controls::{ButtonStyle, KnobSpec, button, knob, lamp, section};
use super::side::{self, caps, chip};
use super::{Palette, Skin, c32, c32a, panel};
use crate::radio::Radio;
use crate::settings::Settings;
use egui::{Align, Align2, CornerRadius, FontId, Id, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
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

#[allow(clippy::too_many_arguments)]
pub fn tab(
    ui: &mut Ui,
    skin: &mut Skin,
    area: Rect,
    s: &mut Settings,
    radio: &Radio,
    notice: Option<&str>,
    actions: &mut Vec<Action>,
    changed: &mut bool,
) {
    let pal = skin.pal.clone();
    let base = Id::unique("recordings panel");
    let x0 = area.left();
    let w = area.width();
    let inner_l = x0 + 12.0;
    let inner_w = w - 24.0;
    let mut force = false;
    let audio = radio.listener.audio_rec.status();
    let iq = radio.listener.iq_rec.status();

    // MARK: Capture
    let sec = Rect::from_min_size(pos2(x0, area.top()), vec2(w, 126.0));
    section(ui, skin, sec, "CAPTURE");
    let y = sec.top() + 18.0;
    let gap = 6.0;
    let bw = (inner_w - 3.0 * gap) / 4.0;
    let cell = |i: f32| Rect::from_min_size(pos2(inner_l + i * (bw + gap), y), vec2(bw, 28.0));
    if button(ui, skin, Id::unique("tab rec audio"), cell(0.0), "● REC", audio.recording && !audio.auto, ButtonStyle::Led)
        .on_hover_text("record the audio, from the pre-roll back (R)")
        .clicked()
    {
        panel::toggle_audio_recording(radio);
    }
    if button(ui, skin, Id::unique("tab rec iq"), cell(1.0), "IQ REC", iq.recording, ButtonStyle::Led)
        .on_hover_text("record the IQ, from the pre-roll back (Shift+R)")
        .clicked()
    {
        panel::toggle_iq_recording(radio);
    }
    let auto_tip =
        if s.squelch_on { "record whenever the squelch opens" } else { "record whenever the squelch opens (turns the squelch on)" };
    if button(ui, skin, Id::unique("tab rec auto"), cell(2.0), "AUTO", s.auto_record, ButtonStyle::Led).on_hover_text(auto_tip).clicked() {
        s.auto_record = !s.auto_record;
        if s.auto_record {
            s.squelch_on = true;
        }
        *changed = true;
    }
    let can_snap = iq.pre_roll_s >= 1.0 && !iq.recording;
    let snap_tip = format!("write the last {:.0} s of IQ to a file now", iq.pre_roll_s);
    if button(ui, skin, Id::unique("tab rec snap"), cell(3.0), "SAVE IQ", false, ButtonStyle::Led).on_hover_text(snap_tip).clicked()
        && can_snap
    {
        radio.listener.iq_rec.start();
        radio.listener.iq_rec.stop();
        force = true;
    }
    // What each recorder is doing.
    let glass = Rect::from_min_max(pos2(inner_l, y + 38.0), pos2(inner_l + inner_w, sec.bottom() - 12.0));
    super::controls::well(skin, glass, 6.0, 6.0);
    let p = ui.painter().clone();
    let audio_fmt = format!("{} {}", s.rec_audio_format.label(), s.rec_audio_sample.label());
    let iq_fmt = format!("{} {}", s.rec_iq_format.label(), s.rec_iq_sample.label());
    for (i, (what, st, fmt)) in [("AUDIO", &audio, audio_fmt), ("IQ", &iq, iq_fmt)].into_iter().enumerate() {
        let cy = glass.top() + 14.0 + i as f32 * 20.0;
        let colour = if st.error.is_some() || st.lost_frames > 0 {
            pal.yellow
        } else if st.recording {
            pal.red
        } else {
            pal.green
        };
        lamp(skin, pos2(glass.left() + 13.0, cy), 3.5, if st.recording || st.error.is_some() { 1.0 } else { 0.35 }, colour);
        caps(&p, pos2(glass.left() + 24.0, cy), Align2::LEFT_CENTER, what, 8.5, c32a(pal.display_text, 0.7));
        let text = if let Some(e) = &st.error {
            e.clone()
        } else if st.lost_frames > 0 {
            format!("the disk fell behind: {} samples lost", st.lost_frames)
        } else if st.recording {
            format!("{} {}  {}  {}", if st.auto { "AUTO" } else { "REC" }, clock(st.seconds), size(st.bytes), fmt)
        } else {
            format!("ready · {:.0} s pre-roll · {fmt}", st.pre_roll_s)
        };
        let col = if st.error.is_some() || st.lost_frames > 0 {
            c32(pal.yellow)
        } else if st.recording {
            c32(pal.red)
        } else {
            c32a(pal.display_text, 0.75)
        };
        let clip = Rect::from_min_max(pos2(glass.left() + 70.0, cy - 9.0), pos2(glass.right() - 8.0, cy + 9.0));
        p.with_clip_rect(clip).text(pos2(clip.left(), cy), Align2::LEFT_CENTER, text, FontId::monospace(10.5), col);
    }

    // MARK: Setup
    let sec = Rect::from_min_size(pos2(x0, sec.bottom() + 16.0), vec2(w, 190.0));
    section(ui, skin, sec, "SETUP");
    let label_w = 52.0;
    let row_h = 22.0;
    let mut y = sec.top() + 18.0;
    let rows_l = inner_l + label_w;
    let rows_w = inner_w - label_w;
    // A stream's formats: the file format, a gap, then the sample format, on equal buttons.
    for (k, kind) in [StreamKind::Audio, StreamKind::Iq].into_iter().enumerate() {
        let (file, sample) = if k == 0 { (s.rec_audio_format, s.rec_audio_sample) } else { (s.rec_iq_format, s.rec_iq_sample) };
        skin.silk(&p, pos2(inner_l, y + row_h / 2.0), Align2::LEFT_CENTER, if k == 0 { "AUDIO" } else { "IQ" }, 8.5, skin.dim());
        let files = kind.file_formats();
        let samples = kind.sample_formats(file);
        let split = 10.0;
        let n = 5.0;
        let bw = (rows_w - split - (n - 2.0) * 4.0) / n;
        let fr = Rect::from_min_size(pos2(rows_l, y), vec2(bw * files.len() as f32 + 4.0 * (files.len() as f32 - 1.0), row_h));
        let opts: Vec<(FileFormat, &str)> = files.iter().map(|f| (*f, f.label())).collect();
        if let Some(f) = side::choice_row(ui, skin, base.with(("file", k)), fr, file, &opts) {
            if k == 0 {
                s.rec_audio_format = f;
                s.rec_audio_sample = kind.nearest(f, s.rec_audio_sample);
            } else {
                s.rec_iq_format = f;
                s.rec_iq_sample = kind.nearest(f, s.rec_iq_sample);
            }
            *changed = true;
        }
        let sr =
            Rect::from_min_size(pos2(fr.right() + split, y), vec2(bw * samples.len() as f32 + 4.0 * (samples.len() as f32 - 1.0), row_h));
        let labels: Vec<(SampleFormat, &str)> = samples.iter().map(|f| (*f, short_sample(*f))).collect();
        if let Some(f) = side::choice_row(ui, skin, base.with(("sample", k)), sr, sample, &labels) {
            if k == 0 {
                s.rec_audio_sample = f;
            } else {
                s.rec_iq_sample = f;
            }
            *changed = true;
        }
        y += row_h + 7.0;
    }
    skin.silk(&p, pos2(inner_l, y + row_h / 2.0), Align2::LEFT_CENTER, "IQ MEM", 8.5, skin.dim());
    let mr = Rect::from_min_size(pos2(rows_l, y), vec2(rows_w, row_h));
    if let Some(mb) = side::choice_row(
        ui,
        skin,
        base.with("mem"),
        mr,
        s.rec_iq_memory_mb,
        &[(512, "512 MB"), (1024, "1 GB"), (2048, "2 GB"), (4096, "4 GB")],
    ) {
        s.rec_iq_memory_mb = mb;
        *changed = true;
    }
    y += row_h + 10.0;
    // The timing: knobs for the pre-roll and the automatic recorder.
    let kw = inner_w / 4.0;
    let kh = sec.bottom() - 8.0 - y;
    let kcell = |i: f32| Rect::from_min_size(pos2(inner_l + i * kw, y), vec2(kw, kh));
    let mut pre = s.rec_pre_roll_s;
    if knob(ui, skin, base.with("pre"), kcell(0.0), &mut pre, KnobSpec::linear(5.0, 120.0, 30.0, 5.0), "PRE-ROLL", |v| format!("{v:.0} s"))
        .on_hover_text("how far back a recording reaches when you start it")
        .changed()
    {
        s.rec_pre_roll_s = pre;
        *changed = true;
    }
    let t = &mut s.auto_timing;
    let mut start = t.start_after;
    if knob(ui, skin, base.with("start"), kcell(1.0), &mut start, KnobSpec::linear(0.5, 10.0, 2.0, 0.5), "AUTO ON", |v| format!("{v:.1} s"))
        .on_hover_text("AUTO starts once the squelch has been open this long")
        .changed()
    {
        t.start_after = start;
        *changed = true;
    }
    let mut stop = choice_index(t.stop_after, &AutoTiming::STOP_CHOICES);
    let n = AutoTiming::STOP_CHOICES.len() as f64 - 1.0;
    if knob(ui, skin, base.with("stop"), kcell(2.0), &mut stop, KnobSpec::linear(0.0, n, 3.0, 1.0), "AUTO OFF", |v| {
        format!("{:.0} s", AutoTiming::STOP_CHOICES[v as usize])
    })
    .on_hover_text("AUTO stops once the squelch has been shut this long")
    .changed()
    {
        t.stop_after = AutoTiming::STOP_CHOICES[stop as usize];
        *changed = true;
    }
    let mut keep = choice_index(t.keep_gaps_up_to, &AutoTiming::KEEP_CHOICES);
    let n = AutoTiming::KEEP_CHOICES.len() as f64 - 1.0;
    if knob(ui, skin, base.with("keep"), kcell(3.0), &mut keep, KnobSpec::linear(0.0, n, 4.0, 1.0), "KEEP GAPS", |v| {
        format!("{:.0} s", AutoTiming::KEEP_CHOICES[v as usize])
    })
    .on_hover_text("pauses up to this long keep their real audio; longer ones are cut short")
    .changed()
    {
        t.keep_gaps_up_to = AutoTiming::KEEP_CHOICES[keep as usize];
        *changed = true;
    }

    // MARK: Files
    let sec = Rect::from_min_max(pos2(x0, sec.bottom() + 16.0), area.max);
    section(ui, skin, sec, "RECORDINGS");
    let folder = s.rec_folder();
    let y = sec.top() + 18.0;
    let open = Rect::from_min_size(pos2(inner_l + inner_w - 64.0, y), vec2(64.0, 26.0));
    let fr = Rect::from_min_max(pos2(inner_l, y), pos2(open.left() - 8.0, y + 26.0));
    let key = base.with("folder text");
    let mut typed: String = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| folder.display().to_string());
    let edit = side::field(ui, skin, fr, base.with("folder"), &mut typed, "~/Music/SubFloor");
    if edit.lost_focus() || (typed.is_empty() && edit.changed()) {
        let t = typed.trim();
        s.rec_folder = (!t.is_empty() && Path::new(t) != sf_record::names::default_folder()).then(|| t.to_string());
        if typed.is_empty() {
            typed = sf_record::names::default_folder().display().to_string();
        }
        *changed = true;
        force = true;
    }
    edit.on_hover_text("where recordings go (Enter to apply)");
    ui.data_mut(|d| d.insert_temp(key, typed));
    if button(ui, skin, base.with("open"), open, "OPEN", false, ButtonStyle::Led)
        .on_hover_text("open the folder in the file manager")
        .clicked()
    {
        let _ = std::fs::create_dir_all(&folder);
        let _ = std::process::Command::new("xdg-open").arg(&folder).spawn();
    }
    let bottom = if notice.is_some() { sec.bottom() - 40.0 } else { sec.bottom() - 12.0 };
    let list_r = Rect::from_min_max(pos2(inner_l, y + 36.0), pos2(inner_l + inner_w, bottom));
    if let Some(n) = notice {
        let galley = p.layout(n.to_string(), FontId::proportional(10.0), c32(pal.yellow), inner_w);
        p.galley(pos2(inner_l, bottom + 6.0), galley, c32(pal.yellow));
    }

    let confirm_id = base.with("confirm");
    let mut confirm: Option<PathBuf> = ui.data(|d| d.get_temp(confirm_id)).flatten();
    let list = entries(&folder, force);
    let playing_audio = radio.player.as_ref().map(|p| p.path.clone());
    let playing_iq = radio.playback.as_ref().map(|p| p.info.path.clone());
    let mut remove: Option<PathBuf> = None;
    let mut g = side::glass(ui, skin, list_r);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut g, |ui| {
        if list.is_empty() {
            side::empty(ui, &pal, "NO RECORDINGS YET", "● REC records the audio, IQ REC the IQ;\nAUTO records whenever the squelch opens.");
        }
        for e in &list {
            let is_playing = playing_audio.as_deref() == Some(e.path.as_path()) || playing_iq.as_deref() == Some(e.path.as_path());
            let asking = confirm.as_deref() == Some(e.path.as_path());
            match file_row(ui, &pal, e, is_playing, asking) {
                Some(FileAction::Play) => actions.push(match (is_playing, e.iq) {
                    (true, true) => Action::StopIq,
                    (true, false) => Action::StopAudio,
                    (false, true) => Action::PlayIq(e.path.clone()),
                    (false, false) => Action::PlayAudio(e.path.clone()),
                }),
                Some(FileAction::AskDelete) => confirm = Some(e.path.clone()),
                Some(FileAction::Delete) => {
                    remove = Some(e.path.clone());
                    confirm = None;
                }
                None => {}
            }
            // The audio player's position, clickable to seek.
            if let Some(pl) = radio.player.as_ref().filter(|pl| pl.path == e.path) {
                let pos = pl.transport.position.load(Ordering::Relaxed) as f64 / pl.rate.max(1) as f64;
                let w = ui.available_width();
                if let Some(t) = seek_bar(ui, skin, base.with(("seek", &e.path)), pos, pl.seconds(), w) {
                    pl.transport.seek((t * pl.rate as f64) as u64);
                }
                ui.add_space(3.0);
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

fn short_sample(f: SampleFormat) -> &'static str {
    match f {
        SampleFormat::Int16 => "16",
        SampleFormat::Int24 => "24",
        SampleFormat::Float32 => "FLOAT",
    }
}

/// The index of the choice nearest `v`.
fn choice_index(v: f64, choices: &[f64]) -> f64 {
    choices.iter().enumerate().min_by(|a, b| (a.1 - v).abs().total_cmp(&(b.1 - v).abs())).map(|(i, _)| i as f64).unwrap_or(0.0)
}

enum FileAction {
    Play,
    AskDelete,
    Delete,
}

/// One recording: its kind, frequency and label, when, how long and how big; a play button, and
/// (on hover) delete.
fn file_row(ui: &mut Ui, pal: &Palette, e: &Entry, playing: bool, asking: bool) -> Option<FileAction> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let hover = ui.rect_contains_pointer(r);
    let p = ui.painter().clone();
    if playing {
        p.rect_filled(r, CornerRadius::same(5), c32a(pal.accent, 0.14));
    } else if hover {
        p.rect_filled(r, CornerRadius::same(5), c32a(pal.display_text, 0.06));
    }
    // The kind.
    let (badge, colour) = if e.iq { ("IQ", pal.yellow) } else { ("AUD", pal.accent) };
    let b = Rect::from_min_size(pos2(r.left() + 5.0, r.top() + 5.0), vec2(30.0, 14.0));
    p.rect_filled(b, CornerRadius::same(3), c32a(colour, 0.85));
    p.text(b.center(), Align2::CENTER_CENTER, badge, FontId::new(8.0, egui::FontFamily::Name("label".into())), c32(pal.bg));
    let ext = e.path.extension().map(|x| x.to_string_lossy().to_uppercase()).unwrap_or_default();
    let ext = if ext == "SIGMF-DATA" { "SIGMF".to_string() } else { ext };
    caps(&p, pos2(b.center().x, r.bottom() - 9.0), Align2::CENTER_CENTER, &ext, 7.0, c32a(pal.display_text, 0.4));
    // Play / stop: a round button, always there.
    let play = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(26.0, 26.0));
    let pr = ui.interact(play, Id::unique(("rec play", &e.path)), Sense::click());
    let ph = pr.hovered();
    p.circle(
        play.center(),
        12.0,
        if playing || ph { c32a(pal.accent, 0.9) } else { c32a(pal.display_text, 0.10) },
        Stroke::new(1.0, c32a(pal.accent, 0.6)),
    );
    let ink = if playing || ph { c32(pal.bg) } else { c32(pal.accent) };
    let c = play.center();
    if playing {
        p.rect_filled(Rect::from_center_size(c, vec2(8.0, 8.0)), CornerRadius::same(1), ink);
    } else {
        p.add(egui::Shape::convex_polygon(vec![c + vec2(-3.0, -5.0), c + vec2(5.5, 0.0), c + vec2(-3.0, 5.0)], ink, Stroke::NONE));
    }
    if ph {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let tip = match (playing, e.iq) {
        (true, _) => "stop",
        (false, true) => "play as the source (the radio pauses)",
        (false, false) => "play through the speakers",
    };
    let mut action = if pr.on_hover_text(tip).clicked() { Some(FileAction::Play) } else { None };
    // Delete, on hover.
    let mut right = play.left() - 6.0;
    if hover || asking {
        let w = if asking { 58.0 } else { 20.0 };
        let del = Rect::from_min_size(pos2(right - w, r.center().y - 10.0), vec2(w, 20.0));
        let (txt, col) = if asking { ("DELETE?", c32(pal.red)) } else { ("×", c32a(pal.display_text, 0.6)) };
        if chip(ui, del, Id::unique(("rec del", &e.path)), txt, col, pal).on_hover_text("delete the file").clicked() {
            action = Some(if asking { FileAction::Delete } else { FileAction::AskDelete });
        }
        right = del.left() - 4.0;
    }
    // Two lines: frequency and label; when, how long, how big.
    let tx = b.right() + 9.0;
    let clip = Rect::from_min_max(pos2(tx, r.top()), pos2(right, r.bottom()));
    let pc = p.with_clip_rect(clip);
    let freq = e.frequency_hz.map(|f| format!("{:.4} MHz", f / 1e6)).unwrap_or_else(|| "—".into());
    let col = if playing { c32(pal.accent) } else { c32(pal.display_text) };
    let f_r = pc.text(pos2(tx, r.top() + 11.0), Align2::LEFT_CENTER, freq, FontId::monospace(11.5), col);
    caps(&pc, pos2(f_r.right() + 8.0, r.top() + 11.0), Align2::LEFT_CENTER, &e.label, 8.5, c32a(pal.display_text, 0.6));
    let when = e
        .start_unix
        .map(|t| {
            let u = sf_record::time::utc(t);
            format!("{:04}-{:02}-{:02} {:02}:{:02}Z", u.year, u.month, u.day, u.hour, u.minute)
        })
        .unwrap_or_default();
    pc.text(
        pos2(tx, r.bottom() - 10.0),
        Align2::LEFT_CENTER,
        format!("{when}  ·  {}  ·  {}", clock(e.seconds), size(e.bytes)),
        FontId::monospace(10.0),
        c32a(pal.display_text, 0.5),
    );
    if action.is_none() && resp.double_clicked() {
        action = Some(FileAction::Play);
    }
    resp.on_hover_text(e.path.display().to_string());
    action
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
    side::glass_style(ui, pal);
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
