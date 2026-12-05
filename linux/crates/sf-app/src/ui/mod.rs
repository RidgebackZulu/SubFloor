//! The front panel: SubFloor's own controls (drawn by sf-gfx's widget shader), laid out like a
//! radio's faceplate, and the spectrum display.

pub mod bookmarks;
pub mod controls;
pub mod decoder;
pub mod display;
pub mod freq;
pub mod panel;
pub mod recordings;
pub mod scan;
pub mod side;

use crate::theme::{Theme, luminance, mix, scale};
use egui::{Align2, Color32, FontFamily, FontId, Pos2, Rect};
use sf_gfx::widgets::Widget;

/// The panel's colours, derived from the Omarchy theme.
#[derive(Clone, Debug)]
pub struct Palette {
    pub light: bool,
    pub backdrop: [f32; 3],
    pub face: [f32; 3],
    pub face_text: [f32; 3],
    pub face_dim: [f32; 3],
    pub metal: [f32; 3],
    pub cap: [f32; 3],
    pub cap_text: [f32; 3],
    pub glass: [f32; 3],
    pub accent: [f32; 3],
    pub red: [f32; 3],
    pub green: [f32; 3],
    pub yellow: [f32; 3],
    pub vfd: [f32; 3],
    pub meter_face: [f32; 3],
    pub meter_ink: [f32; 3],
    pub display_top: [f32; 3],
    pub display_bottom: [f32; 3],
    pub trace: [f32; 3],
    pub grid: [f32; 3],
    /// Text inside the display glass (which stays dark on light themes too).
    pub display_text: [f32; 3],
    pub bg: [f32; 3],
}

impl Palette {
    pub fn from_theme(t: &Theme) -> Self {
        let light = t.light;
        let bg = t.background;
        // A faceplate: dark anodised aluminium (or bare aluminium on light themes), tinted by the theme.
        let face = if light { mix(bg, [0.80, 0.81, 0.83], 0.55) } else { mix(bg, [0.165, 0.175, 0.19], 0.62) };
        let face_text = if light { [0.13, 0.14, 0.16] } else { mix(t.foreground, [0.93, 0.94, 0.96], 0.4) };
        let accent = if luminance(t.accent) < 0.25 { mix(t.accent, [1.0; 3], 0.35) } else { t.accent };
        Self {
            light,
            backdrop: if light { mix(bg, [0.0; 3], 0.06) } else { mix(bg, [0.0; 3], 0.45) },
            face,
            face_text,
            face_dim: mix(face_text, face, 0.45),
            metal: if light { [0.84, 0.86, 0.89] } else { [0.74, 0.77, 0.81] },
            cap: if light { [0.91, 0.92, 0.93] } else { mix(face, [0.0; 3], 0.25) },
            cap_text: if light { [0.15, 0.16, 0.18] } else { [0.88, 0.90, 0.93] },
            glass: mix(mix(bg, [0.0; 3], 0.75), [0.01, 0.015, 0.02], 0.5),
            accent,
            red: t.red,
            green: t.green,
            yellow: t.yellow,
            vfd: mix(accent, [0.55, 1.0, 0.92], 0.25),
            meter_face: [0.92, 0.86, 0.71],
            meter_ink: [0.15, 0.13, 0.11],
            display_top: if light { mix(bg, [0.0; 3], 0.82) } else { mix(bg, [0.0; 3], 0.30) },
            display_bottom: if light { mix(bg, [0.0; 3], 0.90) } else { mix(bg, [0.0; 3], 0.62) },
            trace: mix(accent, [1.0; 3], 0.18),
            grid: if light { [0.62, 0.66, 0.72] } else { mix(t.foreground, bg, 0.55) },
            display_text: if light { [0.88, 0.90, 0.93] } else { t.foreground },
            bg,
        }
    }
}

pub fn c32(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn c32a(c: [f32; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
        (a.clamp(0.0, 1.0) * 255.0) as u8,
    )
}

pub fn rgba(c: [f32; 3], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], a]
}

/// One frame's widgets, collected while the UI is laid out, then drawn under egui's text.
pub struct Skin {
    pub widgets: Vec<Widget>,
    pub ppp: f32,
    pub pal: Palette,
}

impl Skin {
    pub fn new(ppp: f32, pal: Palette) -> Self {
        Self { widgets: Vec::with_capacity(256), ppp, pal }
    }

    /// A rectangle in framebuffer pixels.
    pub fn px(&self, r: Rect) -> [f32; 4] {
        let s = self.ppp;
        [(r.min.x * s).round(), (r.min.y * s).round(), (r.width() * s).round(), (r.height() * s).round()]
    }

    pub fn push(&mut self, w: Widget) {
        self.widgets.push(w);
    }

    /// Silkscreened panel lettering: spaced capitals with a faint engraving shadow.
    pub fn silk(&self, painter: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, size: f32, color: [f32; 3]) -> Rect {
        let font = FontId::new(size, FontFamily::Name("label".into()));
        let job = |c: Color32| {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                text,
                0.0,
                egui::TextFormat { font_id: font.clone(), color: c, extra_letter_spacing: size * 0.08, ..Default::default() },
            );
            job
        };
        let shadow = if self.pal.light { c32a([1.0; 3], 0.55) } else { c32a([0.0; 3], 0.65) };
        let galley = painter.layout_job(job(c32(color)));
        let rect = anchor.anchor_size(pos, galley.size());
        let off = if self.pal.light { egui::vec2(0.0, 0.7) } else { egui::vec2(0.0, -0.7) };
        painter.galley(rect.min - off, painter.layout_job(job(shadow)), shadow);
        painter.galley(rect.min, galley, c32(color));
        rect
    }

    /// A numeric readout in the monospace font.
    pub fn mono(&self, painter: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, size: f32, color: Color32) -> Rect {
        painter.text(pos, anchor, text, FontId::monospace(size), color)
    }

    pub fn face_text(&self) -> [f32; 3] {
        self.pal.face_text
    }

    pub fn dim(&self) -> [f32; 3] {
        scale(self.pal.face_dim, 1.0)
    }
}
