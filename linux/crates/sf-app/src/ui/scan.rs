//! The SCAN tab (S): the scanner's transport and readout, what it scans (bookmark groups or a
//! range), its timing and squelch, and the channels locked out.

use super::controls::{ButtonStyle, KnobSpec, button, knob, lamp, section, well};
use super::side::{self, caps, chip};
use super::{Skin, c32, c32a, display, freq};
use crate::bookmarks::Bookmarks;
use crate::scanner::{ScanSource, Scanner, State};
use crate::settings::Settings;
use egui::{Align2, CornerRadius, FontId, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

/// A bookmark's group, as the scanner names it.
pub fn group_key(group: Option<&str>) -> String {
    match group.map(str::trim).filter(|g| !g.is_empty()) {
        Some(g) => g.to_uppercase(),
        None => "NO GROUP".into(),
    }
}

/// Starts or stops the scanner (S). Starting turns the squelch on: it is what stops the scan.
pub fn toggle(s: &mut Settings, scanner: &mut Scanner) {
    if scanner.running() {
        scanner.stop(None);
    } else {
        s.squelch_on = true;
        scanner.start(crate::scanner::now(), s.vfo_hz, &s.scan);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn tab(
    ui: &mut Ui,
    skin: &mut Skin,
    area: Rect,
    s: &mut Settings,
    bookmarks: &Bookmarks,
    scanner: &mut Scanner,
    squelch_open: bool,
    changed: &mut bool,
) {
    let pal = skin.pal.clone();
    let base = Id::unique("scan tab");
    let x0 = area.left();
    let w = area.width();
    let inner_l = x0 + 12.0;
    let inner_w = w - 24.0;
    let now = crate::scanner::now();
    let p = ui.painter().clone();

    // MARK: Transport
    let sec = Rect::from_min_size(pos2(x0, area.top()), vec2(w, 140.0));
    section(ui, skin, sec, "SCANNER");
    let y = sec.top() + 18.0;
    let gap = 6.0;
    let bw = (inner_w - 3.0 * gap) / 4.0;
    let cell = |i: f32| Rect::from_min_size(pos2(inner_l + i * (bw + gap), y), vec2(bw, 28.0));
    let running = scanner.running();
    if button(ui, skin, base.with("go"), cell(0.0), if running { "■ STOP" } else { "▶ SCAN" }, running, ButtonStyle::Led)
        .on_hover_text("start or stop scanning (S); tuning by hand stops it too")
        .clicked()
    {
        toggle(s, scanner);
        *changed = true;
    }
    let held = scanner.state == State::Held;
    if button(ui, skin, base.with("hold"), cell(1.0), "HOLD", held, ButtonStyle::Led)
        .on_hover_text("stay on this channel, or carry on")
        .clicked()
        && running
    {
        scanner.hold(now);
    }
    if button(ui, skin, base.with("skip"), cell(2.0), "SKIP", false, ButtonStyle::Led).on_hover_text("move on now (Shift+S)").clicked()
        && running
    {
        scanner.advance(now, &s.scan);
    }
    if button(ui, skin, base.with("lock"), cell(3.0), "LOCKOUT", false, ButtonStyle::Led)
        .on_hover_text("pass this channel over from now on")
        .clicked()
        && running
    {
        scanner.lockout(now, &mut s.scan);
        *changed = true;
    }
    // The readout.
    let glass = Rect::from_min_max(pos2(inner_l, y + 38.0), pos2(inner_l + inner_w, sec.bottom() - 12.0));
    well(skin, glass, 6.0, 6.0);
    let text = pal.display_text;
    let (state, colour) = match scanner.state {
        State::Off => ("IDLE", pal.red),
        State::Listening { .. } => ("SCANNING", pal.accent),
        State::Stopped { .. } => ("SIGNAL", pal.green),
        State::Hang { .. } => ("WAITING", pal.yellow),
        State::Held => ("HELD", pal.yellow),
    };
    lamp(skin, pos2(glass.left() + 14.0, glass.top() + 15.0), 4.0, if running { 1.0 } else { 0.25 }, colour);
    let t = caps(&p, pos2(glass.left() + 26.0, glass.top() + 15.0), Align2::LEFT_CENTER, state, 10.5, c32(text));
    if running && let Some(c) = scanner.channels.get(scanner.index) {
        let f = p.text(
            pos2(t.right() + 12.0, glass.top() + 15.0),
            Align2::LEFT_CENTER,
            format!("{:.4} MHz", c.hz / 1e6),
            FontId::monospace(11.0),
            c32(pal.accent),
        );
        let clip = Rect::from_min_max(pos2(f.right() + 8.0, glass.top()), pos2(glass.right() - 8.0, glass.top() + 30.0));
        caps(
            &p.with_clip_rect(clip),
            pos2(clip.left(), glass.top() + 15.0),
            Align2::LEFT_CENTER,
            &c.name.to_uppercase(),
            8.0,
            c32a(text, 0.55),
        );
    }
    let n = scanner.channels.len();
    let line = match scanner.state {
        State::Off => match &scanner.note {
            Some(why) => why.clone(),
            None => format!("{n} channel{} ready · S starts", if n == 1 { "" } else { "s" }),
        },
        State::Stopped { since } => {
            format!("open {:.0} s{}", now - since, if s.scan.dwell_s > 0.0 { format!(" of {:.0}", s.scan.dwell_s) } else { String::new() })
        }
        State::Hang { since, .. } => format!("quiet · moving on in {:.1} s", (s.scan.hang_s - (now - since)).max(0.0)),
        State::Held => "held · HOLD again to carry on".into(),
        State::Listening { .. } => format!("{} of {n} · {:.1} channels/s", scanner.index + 1, scanner.rate(now)),
    };
    p.text(pos2(glass.left() + 12.0, glass.top() + 38.0), Align2::LEFT_CENTER, line, FontId::monospace(10.5), c32a(text, 0.7));
    let bar = Rect::from_min_max(pos2(glass.left() + 12.0, glass.bottom() - 14.0), pos2(glass.right() - 12.0, glass.bottom() - 9.0));
    p.rect_filled(bar, CornerRadius::same(2), c32a(text, 0.08));
    if n > 0 && running {
        let f = (scanner.index as f32 + 0.5) / n as f32;
        let x = bar.left() + bar.width() * f;
        p.rect_filled(Rect::from_min_max(bar.min, pos2(x, bar.bottom())), CornerRadius::same(2), c32a(pal.accent, 0.35));
        p.rect_filled(Rect::from_center_size(pos2(x, bar.center().y), vec2(3.0, 11.0)), CornerRadius::same(1), c32(colour));
    }

    // MARK: Channels
    let sec = Rect::from_min_size(pos2(x0, sec.bottom() + 16.0), vec2(w, 196.0));
    section(ui, skin, sec, "CHANNELS");
    let y = sec.top() + 18.0;
    let src = Rect::from_min_size(pos2(inner_l, y), vec2(inner_w, 24.0));
    if let Some(v) = side::choice_row(
        ui,
        skin,
        base.with("source"),
        src,
        s.scan.source,
        &[(ScanSource::Bookmarks, "BOOKMARKS"), (ScanSource::Range, "RANGE")],
    ) {
        s.scan.source = v;
        scanner.stop(None);
        *changed = true;
    }
    let y = y + 34.0;
    match s.scan.source {
        ScanSource::Bookmarks => {
            // Groups, each scanned or passed over.
            let mut groups: Vec<String> = bookmarks.groups().iter().map(|g| g.to_uppercase()).collect();
            if bookmarks.list.iter().any(|b| b.group.as_deref().is_none_or(|g| g.trim().is_empty())) {
                groups.push("NO GROUP".into());
            }
            let list_r = Rect::from_min_max(pos2(inner_l, y), pos2(inner_l + inner_w, sec.bottom() - 12.0));
            let mut g = side::glass(ui, skin, list_r);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut g, |ui| {
                if groups.is_empty() {
                    side::empty(ui, &pal, "NO BOOKMARKS", "Bookmark channels in LIST, then scan them here.");
                }
                for name in &groups {
                    let count = bookmarks.list.iter().filter(|b| group_key(b.group.as_deref()) == *name).count();
                    let on = !s.scan.skip_groups.contains(name);
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
                    let gp = ui.painter();
                    if resp.hovered() {
                        gp.rect_filled(r, CornerRadius::same(4), c32a(text, 0.06));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let c = pos2(r.left() + 10.0, r.center().y);
                    if on {
                        gp.circle_filled(c, 4.0, c32(pal.green));
                    } else {
                        gp.circle_stroke(c, 3.5, Stroke::new(1.0, c32a(text, 0.4)));
                    }
                    let col = if on { c32(text) } else { c32a(text, 0.45) };
                    caps(gp, pos2(r.left() + 22.0, r.center().y), Align2::LEFT_CENTER, name, 9.0, col);
                    caps(gp, pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, &format!("{count}"), 8.5, c32a(text, 0.45));
                    if resp.on_hover_text(if on { "scanned: click to pass it over" } else { "passed over: click to scan it" }).clicked() {
                        if on {
                            s.scan.skip_groups.push(name.clone());
                        } else {
                            s.scan.skip_groups.retain(|g| g != name);
                        }
                        *changed = true;
                    }
                }
            });
        }
        ScanSource::Range => {
            // From, to, and the step; in the current mode.
            let fw = (inner_w - 90.0 - 16.0) / 2.0;
            for (k, label) in ["FROM", "TO"].into_iter().enumerate() {
                let x = inner_l + k as f32 * (fw + 8.0);
                skin.silk(&p, pos2(x + 2.0, y + 2.0), Align2::LEFT_TOP, label, 8.0, skin.dim());
                let r = Rect::from_min_size(pos2(x, y + 16.0), vec2(fw, 26.0));
                let id = base.with(("range", k));
                let value = if k == 0 { s.scan.start_hz } else { s.scan.stop_hz };
                let key = id.with("text");
                let mut typed: String = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| format!("{:.4}", value / 1e6));
                let resp = side::field(ui, skin, r, id, &mut typed, "MHz");
                if resp.lost_focus() {
                    match freq::parse(&typed, value) {
                        Some(hz) if hz > 0.0 => {
                            if k == 0 {
                                s.scan.start_hz = hz;
                            } else {
                                s.scan.stop_hz = hz;
                            }
                            *changed = true;
                        }
                        _ => {}
                    }
                    ui.data_mut(|d| d.remove::<String>(key));
                } else if resp.has_focus() {
                    ui.data_mut(|d| d.insert_temp(key, typed));
                }
                resp.on_hover_text("MHz, or with k/M: 144.5, 7100k");
            }
            let view_r = Rect::from_min_size(pos2(inner_l + inner_w - 90.0, y + 16.0), vec2(90.0, 26.0));
            if button(ui, skin, base.with("from view"), view_r, "FROM VIEW", false, ButtonStyle::Led)
                .on_hover_text("scan what the display shows")
                .clicked()
            {
                let (start, width) = display::view(s);
                s.scan.start_hz = start;
                s.scan.stop_hz = start + width;
                *changed = true;
            }
            let sy = y + 52.0;
            skin.silk(&p, pos2(inner_l + 2.0, sy + 2.0), Align2::LEFT_TOP, "STEP", 8.0, skin.dim());
            let steps = [
                (1_000.0, "1k"),
                (5_000.0, "5k"),
                (6_250.0, "6.25k"),
                (9_000.0, "9k"),
                (10_000.0, "10k"),
                (12_500.0, "12.5k"),
                (25_000.0, "25k"),
                (100_000.0, "100k"),
            ];
            let r = Rect::from_min_size(pos2(inner_l, sy + 16.0), vec2(inner_w, 22.0));
            if let Some(v) = side::choice_row(ui, skin, base.with("step"), r, s.scan.step_hz, &steps) {
                s.scan.step_hz = v;
                *changed = true;
            }
            let count = crate::scanner::range(s.scan.start_hz, s.scan.stop_hz, s.scan.step_hz).len();
            p.text(
                pos2(inner_l + 2.0, sec.bottom() - 20.0),
                Align2::LEFT_CENTER,
                format!("{count} channels · {} {}", s.mode.label(), freq::span(s.bandwidth_hz)),
                FontId::monospace(10.5),
                c32(skin.dim()),
            );
        }
    }

    // MARK: Timing
    let sec = Rect::from_min_size(pos2(x0, sec.bottom() + 16.0), vec2(w, 112.0));
    section(ui, skin, sec, "TIMING");
    let kw = inner_w / 4.0;
    let kcell = |i: f32| Rect::from_min_size(pos2(inner_l + i * kw, sec.top() + 14.0), vec2(kw, 88.0));
    let mut v = s.scan.listen_ms;
    if knob(
        ui,
        skin,
        base.with("listen"),
        kcell(0.0),
        &mut v,
        KnobSpec { min: 80.0, max: 2000.0, default: 250.0, log: true, step: 10.0, bipolar: false },
        "LISTEN",
        |v| format!("{v:.0} ms"),
    )
    .on_hover_text("how long each channel is listened to")
    .changed()
    {
        s.scan.listen_ms = v;
        *changed = true;
    }
    let mut v = s.scan.hang_s;
    if knob(ui, skin, base.with("hang"), kcell(1.0), &mut v, KnobSpec::linear(0.0, 15.0, 3.0, 0.5), "HANG", |v| format!("{v:.1} s"))
        .on_hover_text("how long to wait for a reply after a signal ends")
        .changed()
    {
        s.scan.hang_s = v;
        *changed = true;
    }
    let mut v = s.scan.dwell_s;
    if knob(ui, skin, base.with("dwell"), kcell(2.0), &mut v, KnobSpec::linear(0.0, 120.0, 0.0, 5.0), "DWELL", |v| {
        if v <= 0.0 { "∞".into() } else { format!("{v:.0} s") }
    })
    .on_hover_text("the longest stay on one signal (∞: as long as it lasts)")
    .changed()
    {
        s.scan.dwell_s = v;
        *changed = true;
    }
    let mut v = s.squelch_db;
    if knob(ui, skin, base.with("sql"), kcell(3.0), &mut v, KnobSpec::linear(-140.0, -20.0, -90.0, 1.0), "SQUELCH", |v| {
        format!("{v:.0} dB")
    })
    .on_hover_text("what stops the scan: the receiver's squelch level")
    .changed()
    {
        s.squelch_db = v;
        s.squelch_on = true;
        *changed = true;
    }
    lamp(skin, pos2(kcell(3.0).right() - 8.0, kcell(3.0).top() + 4.0), 3.0, if squelch_open { 1.0 } else { 0.2 }, pal.green);

    // MARK: Lockouts
    let sec = Rect::from_min_max(pos2(x0, sec.bottom() + 16.0), area.max);
    section(ui, skin, sec, "LOCKOUTS");
    let clear = Rect::from_min_size(pos2(inner_l + inner_w - 70.0, sec.top() + 16.0), vec2(70.0, 24.0));
    let nl = s.scan.lockouts.len();
    skin.silk(&p, pos2(inner_l + 2.0, clear.center().y), Align2::LEFT_CENTER, &format!("{nl} PASSED OVER"), 8.5, skin.dim());
    if button(ui, skin, base.with("clear"), clear, "CLEAR", false, ButtonStyle::Led).on_hover_text("scan every channel again").clicked() {
        s.scan.lockouts.clear();
        *changed = true;
    }
    let list_r = Rect::from_min_max(pos2(inner_l, clear.bottom() + 10.0), pos2(inner_l + inner_w, sec.bottom() - 12.0));
    let mut g = side::glass(ui, skin, list_r);
    let mut remove = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut g, |ui| {
        if s.scan.lockouts.is_empty() {
            side::empty(ui, &pal, "NONE", "LOCKOUT passes a busy channel over.");
        }
        for (i, hz) in s.scan.lockouts.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            let name = bookmarks.list.iter().find(|b| (b.frequency_hz - hz).abs() < 50.0).map(|b| b.name.clone()).unwrap_or_default();
            let f = ui.painter().text(
                pos2(r.left() + 6.0, r.center().y),
                Align2::LEFT_CENTER,
                format!("{:.4} MHz", hz / 1e6),
                FontId::monospace(11.0),
                c32(text),
            );
            caps(ui.painter(), pos2(f.right() + 8.0, r.center().y), Align2::LEFT_CENTER, &name.to_uppercase(), 8.0, c32a(text, 0.5));
            let x = Rect::from_min_size(pos2(r.right() - 22.0, r.top() + 1.0), vec2(20.0, 18.0));
            if chip(ui, x, base.with(("unlock", i)), "×", c32a(text, 0.6), &pal).on_hover_text("scan it again").clicked() {
                remove = Some(i);
            }
        }
    });
    if let Some(i) = remove {
        s.scan.lockouts.remove(i);
        *changed = true;
    }
}
