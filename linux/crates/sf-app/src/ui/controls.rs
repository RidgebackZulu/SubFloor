//! The controls: knobs, selectors, buttons, faders and lamps. Each takes the rectangle it lives in
//! (the panel is laid out like a faceplate, in fixed places), handles its own input, and adds its
//! widget for the GPU to draw.
//!
//! Knobs turn by dragging up and down (Shift for fine), by the wheel, and reset with a
//! double-click.

use super::{Skin, c32, rgba};
use egui::{Align2, Id, Pos2, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use sf_gfx::widgets::{Kind, Widget};

const ANGLE_MIN: f32 = -2.356; // −135°
const ANGLE_MAX: f32 = 2.356;

/// Wheel notches over `rect` this frame (positive: up or away from you). Trackpad scrolling is
/// accumulated into whole notches.
pub fn wheel_notches(ui: &Ui, id: Id, rect: Rect) -> f32 {
    let (plain, modified) = wheel_split(ui, id, rect);
    plain + modified
}

/// Wheel notches over `rect`, split into plain scrolling and scrolling with Ctrl, Shift or Super
/// held (read from each wheel event, as the keys were when it turned).
pub fn wheel_split(ui: &Ui, id: Id, rect: Rect) -> (f32, f32) {
    let plain = wheel_filtered(ui, id.with("plain"), rect, false, true);
    let modified = wheel_filtered(ui, id.with("mod"), rect, true, true);
    (plain, modified)
}

/// As `wheel_split`, but plain scrolling counts a mouse wheel's notches only: a trackpad's smooth
/// scrolling (in points) is left for `trackpad`.
pub fn wheel_split_lines(ui: &Ui, id: Id, rect: Rect) -> (f32, f32) {
    let plain = wheel_filtered(ui, id.with("plain"), rect, false, false);
    let modified = wheel_filtered(ui, id.with("mod"), rect, true, true);
    (plain, modified)
}

/// Two-finger trackpad scrolling over `rect` this frame, in points (no Ctrl, Shift or Super held).
/// Mouse wheels, which scroll in whole notches, are not included.
pub fn trackpad(ui: &Ui, rect: Rect) -> Vec2 {
    if !ui.rect_contains_pointer(rect) {
        return Vec2::ZERO;
    }
    let mut d = Vec2::ZERO;
    ui.input(|i| {
        for e in &i.raw.events {
            if let egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, modifiers, .. } = e
                && !(modifiers.ctrl || modifiers.shift || modifiers.command || modifiers.mac_cmd)
            {
                d += *delta;
            }
        }
    });
    d
}

fn wheel_filtered(ui: &Ui, id: Id, rect: Rect, with_modifier: bool, with_points: bool) -> f32 {
    let hovered = ui.rect_contains_pointer(rect);
    if !hovered {
        return 0.0;
    }
    let mut lines = 0.0f32;
    let mut points = 0.0f32;
    ui.input(|i| {
        for e in &i.raw.events {
            if let egui::Event::MouseWheel { unit, delta, modifiers, .. } = e {
                let m = modifiers.ctrl || modifiers.shift || modifiers.command || modifiers.mac_cmd;
                if m != with_modifier {
                    continue;
                }
                match unit {
                    egui::MouseWheelUnit::Line => lines += delta.y + delta.x,
                    egui::MouseWheelUnit::Page => lines += (delta.y + delta.x) * 10.0,
                    egui::MouseWheelUnit::Point if with_points => points += delta.y + delta.x,
                    egui::MouseWheelUnit::Point => {}
                }
            }
        }
    });
    if points != 0.0 {
        let key = id.with("wheel-acc");
        let acc = ui.data_mut(|d| {
            let a = d.get_temp_mut_or_default::<f32>(key);
            *a += points / 40.0;
            let whole = a.trunc();
            *a -= whole;
            whole
        });
        lines += acc;
    }
    lines
}

#[derive(Clone, Copy, Debug)]
pub struct KnobSpec {
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub log: bool,
    /// Snap to multiples of this (0: continuous).
    pub step: f64,
    /// The ring lights from the middle (for controls centred on zero).
    pub bipolar: bool,
}

impl KnobSpec {
    pub fn linear(min: f64, max: f64, default: f64, step: f64) -> Self {
        Self { min, max, default, log: false, step, bipolar: false }
    }
    pub fn bipolar(mut self) -> Self {
        self.bipolar = true;
        self
    }
    fn frac(&self, v: f64) -> f64 {
        if self.log {
            ((v / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0)
        } else {
            ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
        }
    }
    fn value(&self, f: f64) -> f64 {
        let f = f.clamp(0.0, 1.0);
        let mut v = if self.log { self.min * (self.max / self.min).powf(f) } else { self.min + (self.max - self.min) * f };
        if self.step > 0.0 {
            v = (v / self.step).round() * self.step;
        }
        v.clamp(self.min.min(self.max), self.max.max(self.min))
    }
}

/// A knob with an LED ring, its name above and its value below. `rect` is the whole cell.
#[allow(clippy::too_many_arguments)]
pub fn knob(
    ui: &Ui,
    skin: &mut Skin,
    id: Id,
    rect: Rect,
    value: &mut f64,
    spec: KnobSpec,
    label: &str,
    readout: impl Fn(f64) -> String,
) -> Response {
    let painter = ui.painter();
    let label_h = 13.0;
    let value_h = 14.0;
    let side = (rect.height() - label_h - value_h).min(rect.width());
    let knob_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + label_h + side * 0.5), Vec2::splat(side));
    let response = ui.interact(knob_rect, id, Sense::click_and_drag());
    let mut f = spec.frac(*value);
    let before = *value;
    if response.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        // Hold the unsnapped position between frames so slow drags still move stepped knobs.
        // (Read the drag before `data_mut`: egui's context is locked inside it.)
        let dy = response.drag_delta().y as f64;
        let key = id.with("frac");
        let held = ui.data_mut(|d| {
            let h = d.get_temp_mut_or(key, spec.frac(before));
            *h -= dy / if fine { 900.0 } else { 160.0 };
            *h = h.clamp(0.0, 1.0);
            *h
        });
        f = held;
    } else {
        ui.data_mut(|d| d.remove::<f64>(id.with("frac")));
    }
    let notches = wheel_notches(ui, id, knob_rect);
    if notches != 0.0 {
        if spec.step > 0.0 && !spec.log {
            *value = (*value + notches as f64 * spec.step).clamp(spec.min.min(spec.max), spec.max.max(spec.min));
            f = spec.frac(*value);
        } else {
            f += notches as f64 * 0.02;
        }
    }
    if response.double_clicked() {
        f = spec.frac(spec.default);
    }
    if response.dragged() || (notches != 0.0 && (spec.step == 0.0 || spec.log)) || response.double_clicked() {
        *value = spec.value(f);
    }
    let hot = ui.ctx().animate_bool_with_time(id.with("hot"), response.hovered() || response.dragged(), 0.12);
    let angle = ANGLE_MIN + (ANGLE_MAX - ANGLE_MIN) * spec.frac(*value) as f32;
    let ring_from = if spec.bipolar { (ANGLE_MIN + ANGLE_MAX) * 0.5 } else { ANGLE_MIN };
    // The widget's rectangle includes the LED ring around the knob body.
    let ring_rect = Rect::from_center_size(knob_rect.center(), Vec2::splat(side));
    skin.push(
        Widget::new(Kind::Knob, skin.px(ring_rect))
            .p([angle, 0.0, hot, ring_from])
            .c0(rgba(skin.pal.accent, 1.0))
            .c1(rgba(skin.pal.metal, 1.0))
            .c2([ANGLE_MIN, ANGLE_MAX, 1.0, 21.0]),
    );
    skin.silk(painter, pos2(rect.center().x, rect.top()), Align2::CENTER_TOP, label, 9.5, skin.face_text());
    let vc = if hot > 0.5 { c32(skin.pal.accent) } else { c32(skin.dim()) };
    skin.mono(painter, pos2(rect.center().x, rect.bottom()), Align2::CENTER_BOTTOM, &readout(*value), 10.5, vc);
    let mut response = response;
    if *value != before {
        response.mark_changed();
    }
    response
}

/// A rotary selector: a pointer knob with its positions engraved round it. Click a position to
/// choose it, or turn the knob.
pub fn selector(ui: &Ui, skin: &mut Skin, id: Id, rect: Rect, index: &mut usize, labels: &[&str], title: &str) -> Response {
    let painter = ui.painter();
    let n = labels.len().max(1);
    let title_h = 13.0;
    let area = Rect::from_min_max(pos2(rect.left(), rect.top() + title_h), rect.max);
    // Positions spread over up to 270°, centred on straight up.
    let spread = ((n - 1) as f32 * 0.62).min(4.71);
    let a0 = -spread * 0.5;
    let a1 = spread * 0.5;
    let angle_of = |i: usize| if n == 1 { 0.0 } else { a0 + (a1 - a0) * i as f32 / (n - 1) as f32 };
    // The widget's square holds the body (70 %) and the ring of position dots (90 %); the
    // engraved labels sit just outside the dots.
    let outer = ((area.width() * 0.5 - 26.0).min(area.height() * 0.5 - 9.0)).max(16.0);
    let wside = ((outer - 8.0) / 0.45).max(20.0);
    let center = pos2(area.center().x, area.center().y + 3.0);
    let side = wside * 0.70;
    let knob_rect = Rect::from_center_size(center, Vec2::splat(side));
    let response = ui.interact(knob_rect, id, Sense::click_and_drag());
    let before = *index;
    // Drag: one position per 22 points.
    if response.dragged() {
        let key = id.with("acc");
        let delta = response.drag_delta();
        let steps = ui.data_mut(|d| {
            let a = d.get_temp_mut_or_default::<f32>(key);
            *a += -delta.y + delta.x;
            let s = (*a / 22.0).trunc();
            *a -= s * 22.0;
            s as i32
        });
        *index = (*index as i32 + steps).clamp(0, n as i32 - 1) as usize;
    }
    let notches = wheel_notches(ui, id, knob_rect);
    if notches != 0.0 {
        *index = (*index as i32 + notches.signum() as i32 * notches.abs().max(1.0) as i32).clamp(0, n as i32 - 1) as usize;
    }
    if response.clicked() {
        *index = (*index + 1) % n;
    }
    // The engraved positions, each clickable.
    let label_r = wside * 0.45 + 5.0;
    for (i, l) in labels.iter().enumerate() {
        let a = angle_of(i);
        let p = center + vec2(a.sin(), -a.cos()) * (label_r + 2.0);
        let anchor = if a.abs() < 0.3 {
            Align2::CENTER_BOTTOM
        } else if a < 0.0 {
            if a < -1.9 { Align2::RIGHT_TOP } else { Align2::RIGHT_CENTER }
        } else if a > 1.9 {
            Align2::LEFT_TOP
        } else {
            Align2::LEFT_CENTER
        };
        let col = if i == *index { skin.pal.accent } else { skin.dim() };
        let r = skin.silk(painter, p, anchor, l, 8.5, col);
        if ui.interact(r.expand(2.0), id.with(("pos", i)), Sense::click()).clicked() {
            *index = i;
        }
    }
    let hot = ui.ctx().animate_bool_with_time(id.with("hot"), response.hovered() || response.dragged(), 0.12);
    let angle = angle_of(*index);
    skin.push(
        Widget::new(Kind::Knob, skin.px(Rect::from_center_size(center, Vec2::splat(wside))))
            .p([angle, 2.0, hot, angle])
            .c0(rgba(skin.pal.accent, 1.0))
            .c1(rgba(skin.pal.metal, 1.0))
            .c2([a0, a1, 1.0, n as f32]),
    );
    skin.silk(painter, pos2(rect.center().x, rect.top()), Align2::CENTER_TOP, title, 9.5, skin.face_text());
    let mut response = response;
    if *index != before {
        response.mark_changed();
    }
    response
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// A cap with an indicator lamp strip.
    Led,
    /// The cap itself lights up.
    Lit,
}

/// A push button. Returns its response; `clicked()` toggles or acts.
pub fn button(ui: &Ui, skin: &mut Skin, id: Id, rect: Rect, text: &str, on: bool, style: ButtonStyle) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    let pressed = ui.ctx().animate_bool_with_time(id.with("down"), response.is_pointer_button_down_on(), 0.05);
    let lit = ui.ctx().animate_bool_with_time(id.with("lit"), on, 0.10);
    let style_n = if style == ButtonStyle::Led { 0.0 } else { 1.0 };
    skin.push(
        Widget::new(Kind::Button, skin.px(rect))
            .p([pressed, lit, style_n, 4.0 * skin.ppp])
            .c0(rgba(skin.pal.accent, 1.0))
            .c1(rgba(skin.pal.cap, 1.0)),
    );
    let dy = pressed * 1.2 + if style == ButtonStyle::Led { 3.0 } else { 0.0 };
    let color = if style == ButtonStyle::Lit && lit > 0.5 {
        if skin.pal.light { [0.05; 3] } else { [0.04, 0.05, 0.06] }
    } else {
        skin.pal.cap_text
    };
    let size = if rect.height() < 22.0 { 8.5 } else { 9.5 };
    let painter = ui.painter();
    let font = egui::FontId::new(size, egui::FontFamily::Name("label".into()));
    let mut job = egui::text::LayoutJob::default();
    job.append(text, 0.0, egui::TextFormat { font_id: font, color: c32(color), extra_letter_spacing: size * 0.06, ..Default::default() });
    let galley = painter.layout_job(job);
    let pos = Align2::CENTER_CENTER.anchor_size(rect.center() + vec2(0.0, dy), galley.size()).min;
    painter.galley(pos, galley, c32(color));
    response
}

/// A console fader. `value` runs from `min` to `max` along it.
#[allow(clippy::too_many_arguments)]
pub fn fader(ui: &Ui, skin: &mut Skin, id: Id, rect: Rect, value: &mut f64, min: f64, max: f64, vertical: bool) -> Response {
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let (len, thick) = if vertical { (rect.height(), rect.width()) } else { (rect.width(), rect.height()) };
    let cap = thick * 0.52;
    let before = *value;
    if let Some(p) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let t = if vertical { (rect.bottom() - p.y - cap * 0.5) / (len - cap) } else { (p.x - rect.left() - cap * 0.5) / (len - cap) };
        *value = min + (max - min) * t.clamp(0.0, 1.0) as f64;
    }
    let notches = wheel_notches(ui, id, rect);
    if notches != 0.0 {
        *value = (*value + (max - min) * 0.02 * notches as f64).clamp(min.min(max), max.max(min));
    }
    let f = ((*value - min) / (max - min)).clamp(0.0, 1.0) as f32;
    skin.push(
        Widget::new(Kind::Fader, skin.px(rect))
            .p([f, if vertical { 1.0 } else { 0.0 }, 1.0, 0.0])
            .c0(rgba(skin.pal.accent, 1.0))
            .c1(rgba(if skin.pal.light { [0.94, 0.95, 0.96] } else { [0.30, 0.32, 0.35] }, 1.0))
            .c2(rgba(skin.pal.face_dim, 1.0)),
    );
    let mut response = response;
    if *value != before {
        response.mark_changed();
    }
    response
}

/// An indicator lamp.
pub fn lamp(skin: &mut Skin, center: Pos2, radius: f32, on: f32, color: [f32; 3]) {
    let r = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    skin.push(Widget::new(Kind::Lamp, skin.px(r)).p([on, 0.0, 0.0, 0.0]).c0(rgba(color, 1.0)));
}

/// A recessed window (a display glass, an LCD).
pub fn well(skin: &mut Skin, rect: Rect, radius: f32, depth: f32) {
    skin.push(
        Widget::new(Kind::Well, skin.px(rect))
            .p([radius * skin.ppp, 0.0, 0.0, 0.0])
            .c1(rgba(skin.pal.glass, 1.0))
            .c2([depth, 1.0, 1.0, 0.0]),
    );
}

/// An engraved frame round a group of controls, with its title cut into the top edge.
pub fn section(ui: &Ui, skin: &mut Skin, rect: Rect, title: &str) {
    skin.push(Widget::new(Kind::Groove, skin.px(rect)).p([6.0 * skin.ppp, 0.0, 0.0, 0.0]));
    let painter = ui.painter();
    let font = egui::FontId::new(9.0, egui::FontFamily::Name("label".into()));
    let w = painter.layout_no_wrap(title.to_string(), font, egui::Color32::WHITE).size().x + title.len() as f32 * 0.9 + 12.0;
    // A gap in the groove for the title.
    let gap = Rect::from_min_size(pos2(rect.left() + 10.0, rect.top() - 6.0), vec2(w, 12.0));
    painter.rect_filled(gap, 0.0, c32(skin.pal.face));
    skin.silk(painter, pos2(gap.left() + 6.0, rect.top()), Align2::LEFT_CENTER, title, 9.0, skin.pal.accent);
}

/// The panel's corner screws.
pub fn screws(skin: &mut Skin, rect: Rect, inset: f32, seed: u32) {
    for (i, p) in [
        pos2(rect.left() + inset, rect.top() + inset),
        pos2(rect.right() - inset, rect.top() + inset),
        pos2(rect.left() + inset, rect.bottom() - inset),
        pos2(rect.right() - inset, rect.bottom() - inset),
    ]
    .into_iter()
    .enumerate()
    {
        let r = Rect::from_center_size(p, Vec2::splat(9.0));
        skin.push(
            Widget::new(Kind::Screw, skin.px(r))
                .c1(rgba(skin.pal.metal, 1.0))
                .seed(seed.wrapping_mul(37).wrapping_add(i as u32 * 71) % 360),
        );
    }
}
