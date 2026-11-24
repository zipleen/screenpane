// SPDX-License-Identifier: AGPL-3.0-or-later
//! The stats panel: small line charts of the last minute (network, decoding, CPU, audio), drawn with egui. It takes
//! no input; the app gives the numbers once per second.

use egui::{Color32, Pos2, Rect, Stroke, Vec2};

use crate::MenuFrame;

/// One chart: a title, a unit, and one or more lines of samples (oldest first).
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub title: &'static str,
    pub unit: &'static str,
    pub lines: Vec<(&'static str, Vec<f32>)>,
    /// The y axis goes at least to this (so a quiet line stays flat at the bottom).
    pub min_top: f32,
    /// A value above this is shown in the warning colour (for example a decode time over a frame).
    pub warn_above: Option<f32>,
}

const COLOURS: [Color32; 3] = [Color32::from_rgb(90, 200, 250), Color32::from_rgb(255, 180, 60),
    Color32::from_rgb(160, 230, 120)];
const WARN: Color32 = Color32::from_rgb(255, 110, 90);

/// The panel's egui context.
pub struct StatsView {
    ctx: egui::Context,
    size_px: (u32, u32),
    pixels_per_point: f32,
    time: f64,
    #[cfg_attr(not(test), allow(dead_code))]
    rects: Vec<Rect>,
}

impl StatsView {
    pub fn new(size_px: (u32, u32), pixels_per_point: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        ctx.set_visuals(egui::Visuals::dark());
        ctx.all_styles_mut(|s| {
            for (style, size) in [(egui::TextStyle::Heading, 24.0), (egui::TextStyle::Body, 17.0),
                (egui::TextStyle::Small, 14.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
        });
        Self { ctx, size_px, pixels_per_point, time: 0.0, rects: Vec::new() }
    }

    pub fn size_px(&self) -> (u32, u32) {
        self.size_px
    }

    /// One frame of the panel: `summary` lines under the title, then the charts in two columns.
    pub fn frame(&mut self, title: &str, summary: &[String], charts: &[Chart], dt: f32) -> MenuFrame {
        self.time += dt.max(0.0) as f64;
        let size = Vec2::new(self.size_px.0 as f32, self.size_px.1 as f32) / self.pixels_per_point;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.time),
            ..Default::default()
        };
        let mut rects = Vec::new();
        let out = self.ctx.run_ui(input, |ui| {
            egui::Frame::central_panel(ui.style()).inner_margin(14.0).show(ui, |ui| {
                ui.heading(title);
                for l in summary {
                    ui.label(l);
                }
                ui.add_space(4.0);
                // From the panel size: egui's available width is not bounded here.
                let w = (size.x - 2.0 * 14.0 - 12.0) / 2.0;
                let rows = charts.len().div_ceil(2).max(1);
                let used = ui.cursor().top();
                let h = ((size.y - used - 14.0 - 10.0 * rows as f32) / rows as f32).clamp(60.0, 150.0);
                for pair in charts.chunks(2) {
                    ui.horizontal(|ui| {
                        for c in pair {
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
                            draw_chart(ui.painter(), rect, c);
                            rects.push(rect);
                        }
                    });
                }
            });
        });
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point }
    }
}

fn fmt(v: f32) -> String {
    if !v.is_finite() {
        "-".into()
    } else if v.abs() >= 100.0 {
        format!("{v:.0}")
    } else if v.abs() >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

fn draw_chart(p: &egui::Painter, rect: Rect, c: &Chart) {
    p.rect_filled(rect, 6.0, Color32::from_gray(28));
    let top = c.lines.iter().flat_map(|(_, v)| v.iter().copied()).filter(|v| v.is_finite())
        .fold(c.min_top, f32::max) * 1.1;
    let font = egui::FontId::proportional(15.0);
    // Title and the newest value of each line.
    let mut text = c.title.to_owned();
    for (i, (name, v)) in c.lines.iter().enumerate() {
        let last = v.last().copied().unwrap_or(f32::NAN);
        let colour = match c.warn_above {
            Some(w) if last > w => WARN,
            _ => COLOURS[i % COLOURS.len()],
        };
        let label = if name.is_empty() { format!("{} {}", fmt(last), c.unit) } else { format!("{name} {}", fmt(last)) };
        let at = rect.left_top() + Vec2::new(8.0 + 150.0 * i as f32, 24.0);
        p.text(at, egui::Align2::LEFT_TOP, label, font.clone(), colour);
    }
    if c.lines.iter().any(|(n, _)| !n.is_empty()) {
        text = format!("{text} ({})", c.unit);
    }
    p.text(rect.left_top() + Vec2::new(8.0, 4.0), egui::Align2::LEFT_TOP, text, font.clone(), Color32::from_gray(200));
    p.text(rect.right_top() + Vec2::new(-8.0, 4.0), egui::Align2::RIGHT_TOP, fmt(top), egui::FontId::proportional(12.0),
        Color32::from_gray(120));
    // The lines: newest on the right, 60 samples across.
    let plot = Rect::from_min_max(rect.left_top() + Vec2::new(8.0, 46.0), rect.right_bottom() - Vec2::new(8.0, 6.0));
    if let Some(w) = c.warn_above.filter(|w| *w < top) {
        let y = plot.bottom() - plot.height() * (w / top);
        p.hline(plot.x_range(), y, Stroke::new(1.0, WARN.gamma_multiply(0.5)));
    }
    for (i, (_, v)) in c.lines.iter().enumerate() {
        let n = v.len();
        if n < 2 {
            continue;
        }
        let step = plot.width() / 59.0;
        let start = plot.right() - step * (n.min(60) - 1) as f32;
        let points: Vec<Pos2> = v.iter().skip(n.saturating_sub(60)).enumerate()
            .map(|(k, y)| Pos2::new(start + step * k as f32,
                plot.bottom() - plot.height() * (if y.is_finite() { (y / top).clamp(0.0, 1.0) } else { 0.0 })))
            .collect();
        p.add(egui::Shape::line(points, Stroke::new(2.0, COLOURS[i % COLOURS.len()])));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_charts_that_fit() {
        let mut v = StatsView::new((1200, 1200), 1.5);
        let ramp: Vec<f32> = (0..90).map(|i| i as f32).collect();
        let charts: Vec<Chart> = (0..8).map(|k| Chart {
            title: "Test", unit: "ms",
            lines: if k == 0 { vec![] } else { vec![("a", ramp.clone()), ("b", vec![f32::NAN, 1.0, 2.0])] },
            min_top: 10.0, warn_above: Some(16.7),
        }).collect();
        let f = v.frame("Stats", &["line one".into(), "line two".into()], &charts, 1.0);
        assert!(!f.primitives.is_empty());
        f.discard();
        assert_eq!(v.rects.len(), 8);
        let size = Vec2::new(1200.0, 1200.0) / 1.5;
        for r in &v.rects {
            assert!(r.max.x <= size.x && r.max.y <= size.y, "chart fits: {r:?}");
        }
    }

    #[test]
    fn formats_values() {
        assert_eq!(fmt(123.4), "123");
        assert_eq!(fmt(12.34), "12.3");
        assert_eq!(fmt(1.234), "1.23");
        assert_eq!(fmt(f32::NAN), "-");
    }
}
