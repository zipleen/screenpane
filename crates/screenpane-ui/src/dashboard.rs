// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page of ScreenPane's tab in the SteamVR dashboard (ADR 0012, step 6): hide or show the screens, recentre
//! them, quit. Drawn with egui like the other panels; the pointer is the dashboard's mouse.

use egui::{Pos2, Rect, RichText, Vec2};

use crate::MenuFrame;

/// What the page asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashAction {
    /// Hide the screens, or show them again.
    ToggleScreens,
    Recentre,
    Quit,
}

pub struct DashboardView {
    ctx: egui::Context,
    size_px: (u32, u32),
    pixels_per_point: f32,
    time: f64,
    pointer: Option<Pos2>,
    pressed: bool,
    /// Where each button was in the last frame (points), by name, for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    rects: std::collections::HashMap<&'static str, Rect>,
}

impl DashboardView {
    pub fn new(size_px: (u32, u32), pixels_per_point: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        crate::set_visuals(&ctx);
        ctx.all_styles_mut(|s| {
            for (style, size) in [(egui::TextStyle::Heading, 30.0), (egui::TextStyle::Body, 22.0),
                (egui::TextStyle::Button, 24.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
            s.spacing.item_spacing = Vec2::new(12.0, 14.0);
            s.spacing.button_padding = Vec2::new(16.0, 10.0);
        });
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, rects: Default::default() }
    }

    /// One frame. `hidden`: the screens are hidden now. `pointer`: the mouse on the page as (u, v) in 0..1 (top
    /// left is 0, 0), or None; `pressed`: the left button.
    pub fn frame(&mut self, hidden: bool, pointer: Option<(f32, f32)>, pressed: bool, dt: f32)
        -> (Vec<DashAction>, MenuFrame) {
        self.time += dt.max(0.0) as f64;
        let size = Vec2::new(self.size_px.0 as f32, self.size_px.1 as f32) / self.pixels_per_point;
        let pos = pointer.map(|(u, v)| Pos2::new(u * size.x, v * size.y));
        let events = crate::pointer_events(&mut self.pointer, &mut self.pressed, pos, pressed);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.time),
            predicted_dt: dt,
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut rects = std::collections::HashMap::new();
        let pressed_now = self.pressed;
        let out = self.ctx.run_ui(input, |ui| {
            egui::Frame::central_panel(ui.style()).inner_margin(24.0).show(ui, |ui| {
                ui.heading("ScreenPane");
                ui.label(if hidden {
                    "The screens are hidden. Your game has the controllers."
                } else {
                    "The screens are shown."
                });
                ui.add_space(8.0);
                let wide = [ui.available_width(), 56.0];
                let toggle = if hidden { "Show screens" } else { "Hide screens" };
                for (name, label, action) in [("toggle", toggle, DashAction::ToggleScreens),
                    ("recentre", "Recentre", DashAction::Recentre), ("quit", "Quit ScreenPane", DashAction::Quit)]
                {
                    let r = ui.add_sized(wide, egui::Button::new(RichText::new(label)));
                    rects.insert(name, r.rect);
                    if r.clicked() {
                        actions.push(action);
                    }
                }
            });
            if let Some(p) = pos {
                crate::pointer_dot(ui.ctx(), p, pressed_now);
            }
        });
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (actions, MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (800, 480);

    fn run(v: &mut DashboardView, hidden: bool, at: Option<(f32, f32)>, pressed: bool) -> Vec<DashAction> {
        let (a, f) = v.frame(hidden, at, pressed, 0.016);
        f.discard();
        a
    }

    fn click(v: &mut DashboardView, hidden: bool, name: &str) -> Vec<DashAction> {
        let r = *v.rects.get(name).unwrap_or_else(|| panic!("no button {name:?}"));
        let size = Vec2::new(SIZE.0 as f32, SIZE.1 as f32) / v.pixels_per_point;
        let uv = (r.center().x / size.x, r.center().y / size.y);
        run(v, hidden, Some(uv), false);
        run(v, hidden, Some(uv), true);
        let a = run(v, hidden, Some(uv), false);
        run(v, hidden, None, false);
        a
    }

    #[test]
    fn buttons_give_their_actions() {
        let mut v = DashboardView::new(SIZE, 1.0);
        run(&mut v, false, None, false);
        assert_eq!(click(&mut v, false, "toggle"), vec![DashAction::ToggleScreens]);
        assert_eq!(click(&mut v, true, "toggle"), vec![DashAction::ToggleScreens]);
        assert_eq!(click(&mut v, false, "recentre"), vec![DashAction::Recentre]);
        assert_eq!(click(&mut v, false, "quit"), vec![DashAction::Quit]);
    }

    #[test]
    fn no_pointer_no_action() {
        let mut v = DashboardView::new(SIZE, 1.0);
        assert!(run(&mut v, false, None, false).is_empty());
        assert!(run(&mut v, true, None, false).is_empty());
    }
}
