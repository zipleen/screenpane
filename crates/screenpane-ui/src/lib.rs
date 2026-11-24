// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-ui: the menu in XR (ADR 0004), built with egui. No Vulkan or OpenXR here: the app gives the pointer
//! (where the controller ray hits the menu panel, and the trigger), this crate gives back the actions and egui's
//! output, which `screenpane-render` draws into the menu's swapchain image.

use egui::{Pos2, Rect, Vec2};

/// What the menu shows: the current settings.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuState {
    /// One line about the connection (host, pictures per second).
    pub status: String,
    pub passthrough: bool,
    /// Curtain of a shared session; None when it does not apply (a separate session, or clips).
    pub curtain: Option<bool>,
    pub dual: bool,
    pub dynamic_resolution: bool,
    /// Width of one screen, distance and height, metres.
    pub width_m: f32,
    pub distance_m: f32,
    pub height_m: f32,
}

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Passthrough(bool),
    Curtain(bool),
    Dual(bool),
    DynamicResolution(bool),
    Width(f32),
    Distance(f32),
    Height(f32),
    Recentre,
    Close,
    Quit,
}

/// Limits of the sliders (the same as the grip controls in `screenpane-input`).
pub const WIDTH_M: (f32, f32) = (0.3, 4.0);
pub const DISTANCE_M: (f32, f32) = (0.4, 6.0);
pub const HEIGHT_M: (f32, f32) = (-1.0, 1.0);

/// The menu's egui context and pointer state.
pub struct Menu {
    ctx: egui::Context,
    /// Size of the menu image, pixels.
    size_px: (u32, u32),
    pixels_per_point: f32,
    time: f64,
    pointer: Option<Pos2>,
    pressed: bool,
    /// Where each named widget was in the last frame (points), for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    rects: std::collections::HashMap<&'static str, Rect>,
}

/// egui's output for one frame, ready for the renderer.
pub struct MenuFrame {
    pub primitives: Vec<egui::ClippedPrimitive>,
    pub textures_delta: egui::TexturesDelta,
    pub pixels_per_point: f32,
}

impl MenuFrame {
    /// Drops this frame without drawing it. egui wants every texture change applied or cleared.
    pub fn discard(mut self) {
        self.textures_delta.clear();
    }
}

impl Menu {
    /// A menu drawn into an image of `size_px` pixels, at `pixels_per_point`.
    pub fn new(size_px: (u32, u32), pixels_per_point: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        ctx.set_visuals(egui::Visuals::dark());
        // Larger text and targets than on a desktop: the menu is aimed at with a controller ray.
        ctx.all_styles_mut(|s| {
            for (style, size) in [(egui::TextStyle::Heading, 30.0), (egui::TextStyle::Body, 22.0),
                (egui::TextStyle::Button, 22.0), (egui::TextStyle::Small, 16.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
            s.spacing.item_spacing = Vec2::new(14.0, 14.0);
            s.spacing.button_padding = Vec2::new(16.0, 10.0);
            s.spacing.slider_width = 360.0;
            s.spacing.interact_size.y = 40.0;
        });
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, rects: Default::default() }
    }

    pub fn size_px(&self) -> (u32, u32) {
        self.size_px
    }

    fn size_points(&self) -> Vec2 {
        Vec2::new(self.size_px.0 as f32, self.size_px.1 as f32) / self.pixels_per_point
    }

    /// One frame. `pointer`: where the ray hits the menu panel as (u, v) in 0..1, or None; `pressed`: the trigger.
    pub fn frame(&mut self, state: &MenuState, pointer: Option<(f32, f32)>, pressed: bool, dt: f32)
        -> (Vec<Action>, MenuFrame) {
        self.time += dt.max(0.0) as f64;
        let size = self.size_points();
        let mut events = Vec::new();
        let pos = pointer.map(|(u, v)| Pos2::new(u * size.x, v * size.y));
        match pos {
            Some(p) => {
                if self.pointer != Some(p) {
                    events.push(egui::Event::PointerMoved(p));
                }
                if pressed != self.pressed {
                    events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed,
                        modifiers: Default::default() });
                }
            }
            None if self.pointer.is_some() => {
                if self.pressed {
                    let p = self.pointer.unwrap_or_default();
                    events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary,
                        pressed: false, modifiers: Default::default() });
                }
                events.push(egui::Event::PointerGone);
            }
            None => {}
        }
        self.pointer = pos;
        self.pressed = pressed && pos.is_some();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.time),
            predicted_dt: dt,
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut rects = std::collections::HashMap::new();
        let out = self.ctx.run_ui(input, |ui| draw(ui, state, &mut actions, &mut rects));
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (actions, MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point })
    }
}

/// The menu's widgets.
fn draw(ui: &mut egui::Ui, s: &MenuState, actions: &mut Vec<Action>, rects: &mut std::collections::HashMap<&'static str, Rect>) {
    egui::Frame::central_panel(ui.style()).inner_margin(24.0).show(ui, |ui| {
        ui.heading("ScreenPane");
        ui.label(&s.status);
        ui.separator();
        let mut choice = |ui: &mut egui::Ui, label: &str, names: [&'static str; 2], value: bool, make: fn(bool) -> Action| {
            ui.horizontal(|ui| {
                ui.label(label);
                for (name, v) in names.iter().zip([true, false]) {
                    let r = ui.selectable_label(value == v, *name);
                    rects.insert(name, r.rect);
                    if r.clicked() && value != v {
                        actions.push(make(v));
                    }
                }
            });
        };
        choice(ui, "Background", ["Room", "Black"], s.passthrough, Action::Passthrough);
        if let Some(c) = s.curtain {
            choice(ui, "Mac's own display", ["Curtain", "Show"], c, Action::Curtain);
        }
        choice(ui, "Screens", ["Two", "One"], s.dual, Action::Dual);
        choice(ui, "Resolution", ["Follows size", "Fixed"], s.dynamic_resolution, Action::DynamicResolution);
        ui.separator();
        let mut slider = |ui: &mut egui::Ui, name: &'static str, value: f32, range: (f32, f32), make: fn(f32) -> Action| {
            ui.horizontal(|ui| {
                ui.label(name);
                let mut v = value;
                let r = ui.add(egui::Slider::new(&mut v, range.0..=range.1).suffix(" m").fixed_decimals(2));
                rects.insert(name, r.rect);
                if r.changed() {
                    actions.push(make(v));
                }
            });
        };
        slider(ui, "Size", s.width_m, WIDTH_M, Action::Width);
        slider(ui, "Distance", s.distance_m, DISTANCE_M, Action::Distance);
        slider(ui, "Height", s.height_m, HEIGHT_M, Action::Height);
        ui.separator();
        ui.horizontal(|ui| {
            for (name, a) in [("Recentre", Action::Recentre), ("Close menu", Action::Close), ("Quit", Action::Quit)] {
                let r = ui.button(name);
                rects.insert(name, r.rect);
                if r.clicked() {
                    actions.push(a);
                }
            }
        });
        ui.label(egui::RichText::new("Grip on a screen: move it. Grip + stick: distance and size.").small());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> MenuState {
        MenuState { status: "test".into(), passthrough: true, curtain: Some(true), dual: false,
            dynamic_resolution: false, width_m: 1.8, distance_m: 1.5, height_m: 0.0 }
    }

    /// Clicks the widget `name`: aim, press, release. Returns the actions of the release frame.
    fn click(m: &mut Menu, s: &MenuState, name: &str) -> Vec<Action> {
        let r = m.rects[name];
        let size = m.size_points();
        let uv = (r.center().x / size.x, r.center().y / size.y);
        run(m, s, Some(uv), false);
        run(m, s, Some(uv), true);
        run(m, s, Some(uv), false)
    }

    fn run(m: &mut Menu, s: &MenuState, at: Option<(f32, f32)>, pressed: bool) -> Vec<Action> {
        let (a, out) = m.frame(s, at, pressed, 0.016);
        out.discard();
        a
    }

    #[test]
    fn buttons_give_actions() {
        let mut m = Menu::new((1200, 960), 1.5);
        let s = state();
        let (a, out) = m.frame(&s, None, false, 0.016);
        assert!(a.is_empty());
        assert!(!out.primitives.is_empty(), "the menu draws something");
        assert!(!out.textures_delta.set.is_empty(), "the font texture comes with the first frame");
        out.discard();
        for name in ["Black", "Show", "Two", "Follows size", "Size", "Recentre", "Quit"] {
            let r = m.rects[name];
            assert!(r.max.x <= 800.0 && r.max.y <= 640.0, "{name} fits in the menu: {r:?}");
        }
        assert_eq!(click(&mut m, &s, "Black"), vec![Action::Passthrough(false)]);
        assert_eq!(click(&mut m, &s, "Show"), vec![Action::Curtain(false)]);
        assert_eq!(click(&mut m, &s, "Two"), vec![Action::Dual(true)]);
        assert_eq!(click(&mut m, &s, "Recentre"), vec![Action::Recentre]);
        assert_eq!(click(&mut m, &s, "Quit"), vec![Action::Quit]);
        assert_eq!(click(&mut m, &s, "Room"), vec![], "already chosen: no action");
    }

    #[test]
    fn no_curtain_choice_without_a_shared_session() {
        let mut m = Menu::new((1200, 960), 1.5);
        let s = MenuState { curtain: None, ..state() };
        run(&mut m, &s, None, false);
        assert!(!m.rects.contains_key("Show"));
    }

    #[test]
    fn dragging_the_size_slider_changes_the_size() {
        let mut m = Menu::new((1200, 960), 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        let r = m.rects["Size"];
        let size = m.size_points();
        let at = |x: f32| Some((x / size.x, r.center().y / size.y));
        run(&mut m, &s, at(r.left() + 20.0), false);
        run(&mut m, &s, at(r.left() + 20.0), true);
        let a = run(&mut m, &s, at(r.right() - 120.0), true);
        let width = a.iter().find_map(|a| if let Action::Width(w) = a { Some(*w) } else { None });
        assert!(width.is_some_and(|w| w > 1.8), "{a:?}");
    }
}
