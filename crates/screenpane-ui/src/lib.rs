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
    /// Some: show the Connect page (host, account, password, on-screen keyboard) instead of the settings.
    pub connect: Option<ConnectState>,
}

/// A text field of the Connect page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Host,
    User,
    Password,
}

/// What the Connect page shows. The password itself never reaches the menu (or egui): only its length.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectState {
    pub host: String,
    pub user: String,
    pub password_len: usize,
    pub focus: Field,
    /// Why the last try failed (for example a wrong password).
    pub error: Option<String>,
    /// A connection is being made.
    pub busy: bool,
}

/// A key typed into a text field: from the on-screen keyboard, or a Bluetooth keyboard (`text_key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey {
    Char(char),
    Backspace,
    /// Enter: connect.
    Enter,
    /// Tab: the next field.
    Tab,
}

/// A keyboard's X11 keysym (from `screenpane-hid`) as text input, or None for other keys.
pub fn text_key(keysym: u32) -> Option<TextKey> {
    match keysym {
        0xff08 => Some(TextKey::Backspace),
        0xff0d | 0xff8d => Some(TextKey::Enter),
        0xff09 => Some(TextKey::Tab),
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym).map(TextKey::Char),
        k if k & 0xff00_0000 == 0x0100_0000 => char::from_u32(k & 0x00ff_ffff).map(TextKey::Char),
        _ => None,
    }
}

impl Field {
    /// The field after this one (Tab, Next).
    pub fn next(self) -> Field {
        match self {
            Field::Host => Field::User,
            Field::User => Field::Password,
            Field::Password => Field::Host,
        }
    }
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
    /// Connect page: a field was chosen, or a key typed into the chosen field.
    Focus(Field),
    Key(TextKey),
    Connect,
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
    /// On-screen keyboard: Shift (for one key) and the symbols page.
    keys: Keyboard,
    /// Where each named widget was in the last frame (points), for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    rects: std::collections::HashMap<String, Rect>,
}

/// The on-screen keyboard's own state.
#[derive(Clone, Copy, Debug, Default)]
struct Keyboard {
    shift: bool,
    symbols: bool,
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
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, keys: Keyboard::default(),
            rects: Default::default() }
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
        let mut rects = Rects::new();
        let keys = &mut self.keys;
        let out = self.ctx.run_ui(input, |ui| match &state.connect {
            Some(c) => draw_connect(ui, c, keys, &mut actions, &mut rects),
            None => draw(ui, state, &mut actions, &mut rects),
        });
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (actions, MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point })
    }
}

/// The menu's widgets.
type Rects = std::collections::HashMap<String, Rect>;

/// The Connect page: three fields and an on-screen keyboard.
fn draw_connect(ui: &mut egui::Ui, c: &ConnectState, kb: &mut Keyboard, actions: &mut Vec<Action>, rects: &mut Rects) {
    egui::Frame::central_panel(ui.style()).inner_margin(20.0).show(ui, |ui| {
        ui.heading("Connect to your Mac");
        if let Some(e) = &c.error {
            ui.colored_label(egui::Color32::from_rgb(255, 120, 100), e);
        }
        let dots = "\u{2022}".repeat(c.password_len);
        for (field, label, text) in [(Field::Host, "Mac", c.host.as_str()), (Field::User, "Account", c.user.as_str()),
            (Field::Password, "Password", dots.as_str())] {
            ui.horizontal(|ui| {
                ui.add_sized([130.0, 36.0], egui::Label::new(label));
                let shown = if c.focus == field { format!("{text}|") } else { text.to_owned() };
                let r = ui.add_sized([560.0, 40.0], egui::Button::selectable(c.focus == field, shown));
                rects.insert(label.to_owned(), r.rect);
                if r.clicked() {
                    actions.push(Action::Focus(field));
                }
            });
        }
        ui.add_space(6.0);
        let rows: [&str; 4] = if kb.symbols {
            ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~\u{20ac}\u{a3}\u{a7}"]
        } else {
            ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"]
        };
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for row in rows {
            ui.horizontal(|ui| {
                for ch in row.chars() {
                    let ch = if kb.shift { ch.to_uppercase().next().unwrap_or(ch) } else { ch };
                    let r = ui.add_sized([64.0, 46.0], egui::Button::new(ch.to_string()));
                    rects.insert(format!("key {ch}"), r.rect);
                    if r.clicked() {
                        actions.push(Action::Key(TextKey::Char(ch)));
                        kb.shift = false;
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            let mut key = |ui: &mut egui::Ui, name: &str, w: f32, selected: bool| {
                let r = ui.add_sized([w, 46.0], egui::Button::selectable(selected, name));
                rects.insert(name.to_owned(), r.rect);
                r.clicked()
            };
            if key(ui, "Shift", 90.0, kb.shift) {
                kb.shift = !kb.shift;
            }
            if key(ui, if kb.symbols { "abc" } else { "#+=" }, 80.0, false) {
                kb.symbols = !kb.symbols;
            }
            if key(ui, "space", 200.0, false) {
                actions.push(Action::Key(TextKey::Char(' ')));
            }
            if key(ui, "\u{232b}", 80.0, false) {
                actions.push(Action::Key(TextKey::Backspace));
            }
            if key(ui, "Next", 90.0, false) {
                actions.push(Action::Key(TextKey::Tab));
            }
            ui.add_enabled_ui(!c.busy, |ui| {
                let r = ui.add_sized([150.0, 46.0], egui::Button::new(if c.busy { "Connecting" } else { "Connect" }));
                rects.insert("Connect".to_owned(), r.rect);
                if r.clicked() {
                    actions.push(Action::Connect);
                }
            });
        });
        ui.horizontal(|ui| {
            let r = ui.button("Quit");
            rects.insert("Quit".to_owned(), r.rect);
            if r.clicked() {
                actions.push(Action::Quit);
            }
            ui.label(egui::RichText::new("A Bluetooth keyboard types here too.").small());
        });
    });
}

fn draw(ui: &mut egui::Ui, s: &MenuState, actions: &mut Vec<Action>, rects: &mut Rects) {
    egui::Frame::central_panel(ui.style()).inner_margin(24.0).show(ui, |ui| {
        ui.heading("ScreenPane");
        ui.label(&s.status);
        ui.separator();
        let mut choice = |ui: &mut egui::Ui, label: &str, names: [&'static str; 2], value: bool, make: fn(bool) -> Action| {
            ui.horizontal(|ui| {
                ui.label(label);
                for (name, v) in names.iter().zip([true, false]) {
                    let r = ui.selectable_label(value == v, *name);
                    rects.insert(name.to_string(), r.rect);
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
                rects.insert(name.to_string(), r.rect);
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
                rects.insert(name.to_string(), r.rect);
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
            dynamic_resolution: false, width_m: 1.8, distance_m: 1.5, height_m: 0.0, connect: None }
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

    fn connect_state() -> MenuState {
        MenuState { connect: Some(ConnectState { host: "mac.local".into(), user: "me".into(), password_len: 3,
            focus: Field::Password, error: Some("wrong password".into()), busy: false }), ..state() }
    }

    #[test]
    fn connect_page_types_and_connects() {
        let mut m = Menu::new((1200, 960), 1.5);
        let s = connect_state();
        run(&mut m, &s, None, false);
        let size = m.size_points();
        for (name, r) in &m.rects {
            assert!(r.max.x <= size.x && r.max.y <= size.y, "{name} fits in the menu: {r:?}");
        }
        assert_eq!(click(&mut m, &s, "key q"), vec![Action::Key(TextKey::Char('q'))]);
        assert_eq!(click(&mut m, &s, "Shift"), vec![]);
        run(&mut m, &s, None, false); // the keys show Shift from the next frame
        assert_eq!(click(&mut m, &s, "key Q"), vec![Action::Key(TextKey::Char('Q'))], "Shift: upper case");
        assert_eq!(click(&mut m, &s, "key w"), vec![Action::Key(TextKey::Char('w'))], "Shift was for one key");
        assert_eq!(click(&mut m, &s, "#+="), vec![]);
        run(&mut m, &s, None, false);
        assert_eq!(click(&mut m, &s, "key @"), vec![Action::Key(TextKey::Char('@'))]);
        assert_eq!(click(&mut m, &s, "\u{232b}"), vec![Action::Key(TextKey::Backspace)]);
        assert_eq!(click(&mut m, &s, "Account"), vec![Action::Focus(Field::User)]);
        assert_eq!(click(&mut m, &s, "Connect"), vec![Action::Connect]);
    }

    #[test]
    fn busy_connect_page_cannot_connect_again() {
        let mut m = Menu::new((1200, 960), 1.5);
        let mut s = connect_state();
        if let Some(c) = s.connect.as_mut() {
            c.busy = true;
        }
        run(&mut m, &s, None, false);
        assert_eq!(click(&mut m, &s, "Connect"), vec![]);
    }

    #[test]
    fn keyboard_keysyms_become_text() {
        assert_eq!(text_key(0x61), Some(TextKey::Char('a')));
        assert_eq!(text_key(0xe7), Some(TextKey::Char('\u{e7}')));
        assert_eq!(text_key(0x0100_20ac), Some(TextKey::Char('\u{20ac}')));
        assert_eq!(text_key(0xff08), Some(TextKey::Backspace));
        assert_eq!(text_key(0xff0d), Some(TextKey::Enter));
        assert_eq!(text_key(0xffe1), None, "Shift alone types nothing");
    }
}
