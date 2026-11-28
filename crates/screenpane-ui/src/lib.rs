// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-ui: the menu in XR (ADR 0004), built with egui. No Vulkan or OpenXR here: the app gives the pointer
//! (where the controller ray hits the menu panel, and the trigger), this crate gives back the actions and egui's
//! output, which `screenpane-render` draws into the menu's swapchain image.
//!
//! Two pages: the settings (tabs Display, Mac, Mic, Input, Debug) while connected, and the Connect page (tabs Mac,
//! Saved, Options) before.

pub mod stats;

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
    /// Two screens: the angle of the second one to the first (degrees), None for the arc around the user; and
    /// the arc's angle, shown while on the arc.
    pub side_angle_deg: Option<f32>,
    pub arc_angle_deg: f32,
    /// Size of the pointer (the Mac's cursor), 1 = its own size.
    pub cursor_scale: f32,
    /// The stats panel is shown.
    pub stats_panel: bool,
    /// Debug log lines are written (per-tile picture lines, Wi-Fi link).
    pub debug_log: bool,
    /// The converter converts and copies the whole canvas for every update (else only changed tiles).
    pub full_canvas_copy: bool,
    /// After a lost packet: keep showing the damaged picture (smear) instead of freezing the tile.
    pub smear_after_loss: bool,
    /// What the Mac reports about its own display (curtain state), if known.
    pub mac_state: Option<String>,
    /// Scrolling (stick and mouse wheel): speed factor (1 = default) and reversed direction.
    pub scroll_speed: f32,
    pub scroll_reverse: bool,
    /// Keyboard layouts to offer (labels) and the one in use (None: not in the list).
    pub layouts: Vec<&'static str>,
    pub layout: Option<usize>,
    /// Some: show the Connect page (host, account, password, on-screen keyboard) instead of the settings.
    pub connect: Option<ConnectState>,
    /// The microphone to the Mac (the Mic tab).
    pub mic: MicState,
}

/// A text field of the Mic tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicField {
    /// The pairing code that the Mac shows.
    Code,
    /// The PIN that saves the pairing, or opens a saved one.
    Pin,
}

/// What the Mic tab offers below the switch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MicPanel {
    #[default]
    NoMac,
    /// Not paired with this Mac.
    Unpaired,
    /// Asked: waiting for Allow on the Mac.
    Waiting,
    /// The Mac shows a code to type here.
    Code { code: String, pin_len: usize, focus: MicField },
    /// Something slow is happening.
    Working(String),
    /// A saved pairing waits for its PIN.
    Locked { pin_len: usize },
    Paired,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MicState {
    /// The switch.
    pub enabled: bool,
    /// One line: off, live, why not.
    pub status: String,
    pub panel: MicPanel,
    /// Why the last pairing or PIN failed.
    pub error: Option<String>,
}

/// A text field of the Connect page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Host,
    User,
    Password,
    /// The PIN that encrypts a saved password (ADR 0008).
    Pin,
}

/// Connection options chosen on the Connect page (they apply when connecting, and are kept per saved Mac).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectOptions {
    /// Log in to a session of your own (else: share the screen of the user at the Mac).
    pub separate: bool,
    pub curtain: bool,
    pub dual: bool,
    pub dynamic_resolution: bool,
    pub audio: bool,
    /// Save the password, encrypted with the PIN, after the Mac accepts it.
    pub save_password: bool,
}

/// One option of `ConnectOptions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opt {
    Separate,
    Curtain,
    Dual,
    DynamicResolution,
    Audio,
    SavePassword,
}

/// What the Connect page shows. The password itself never reaches the menu (or egui): only its length.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectState {
    pub host: String,
    pub user: String,
    pub password_len: usize,
    pub pin_len: usize,
    /// A password is saved for this Mac and account: the PIN alone connects.
    pub saved_password: bool,
    pub focus: Field,
    /// Why the last try failed (for example a wrong password).
    pub error: Option<String>,
    /// A connection is being made.
    pub busy: bool,
    /// Saved Macs (host, account), newest first.
    pub servers: Vec<(String, String)>,
    pub options: ConnectOptions,
    /// The address of a computer on the Frame's USB cable network, when that link is up.
    pub usb_mac: Option<String>,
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
            Field::Password => Field::Pin,
            Field::Pin => Field::Host,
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
    /// The second screen's angle to the first (degrees), or None for the arc.
    SideAngle(Option<f32>),
    CursorScale(f32),
    StatsPanel(bool),
    DebugLog(bool),
    FullCanvasCopy(bool),
    SmearAfterLoss(bool),
    ScrollSpeed(f32),
    ScrollReverse(bool),
    Recentre,
    /// Keyboard layout: index in `MenuState::layouts`.
    Layout(usize),
    /// Back to the Connect page.
    Disconnect,
    Close,
    Quit,
    /// Connect page: a field was chosen, or a key typed into the chosen field.
    Focus(Field),
    Key(TextKey),
    Connect,
    /// Use the computer on the USB cable as the Mac.
    UseUsbMac,
    /// Connect page: fill in saved Mac `i`, or forget it.
    UseServer(usize),
    ForgetServer(usize),
    Option(Opt, bool),
    /// Mic tab: the switch, pair with this Mac, stop pairing, send the typed code, open the saved pairing with the
    /// typed PIN, forget the pairing, choose a field.
    Mic(bool),
    MicPair,
    MicCancel,
    MicConfirm,
    MicUnlock,
    MicForget,
    MicFocus(MicField),
}

/// Limits of the sliders (the same as the grip controls in `screenpane-input`).
pub const WIDTH_M: (f32, f32) = (0.3, 4.0);
pub const DISTANCE_M: (f32, f32) = (0.4, 6.0);
pub const HEIGHT_M: (f32, f32) = (-1.0, 1.0);
pub const CURSOR_SCALE: (f32, f32) = (0.5, 8.0);
pub const SCROLL_SPEED: (f32, f32) = (0.25, 8.0);
/// One press of Bigger/Smaller or Closer/Farther: this factor.
pub const STEP: f32 = 1.15;
/// One press of Flatter/Turn in: this many degrees; and the largest side angle (`screenpane_input::Layout`).
pub const SIDE_STEP_DEG: f32 = 10.0;
pub const MAX_SIDE_ANGLE_DEG: f32 = 90.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SettingsTab {
    #[default]
    Display,
    Mac,
    Mic,
    Input,
    Debug,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ConnectTab {
    #[default]
    Mac,
    Saved,
    Options,
}

/// The menu's egui context and pointer state.
pub struct Menu {
    ctx: egui::Context,
    /// Size of the menu image, pixels.
    size_px: (u32, u32),
    pixels_per_point: f32,
    time: f64,
    pointer: Option<Pos2>,
    pressed: bool,
    ui: UiState,
    /// Where each named widget was in the last frame (points), for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    rects: Rects,
}

/// The menu's own state: tabs and the on-screen keyboard (Shift for one key, the symbols page).
#[derive(Clone, Copy, Debug, Default)]
struct UiState {
    tab: SettingsTab,
    connect_tab: ConnectTab,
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

type Rects = std::collections::HashMap<String, Rect>;

impl Menu {
    /// A menu drawn into an image of `size_px` pixels, at `pixels_per_point`.
    pub fn new(size_px: (u32, u32), pixels_per_point: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        ctx.set_visuals(egui::Visuals::dark());
        // Larger text and targets than on a desktop: the menu is aimed at with a controller ray.
        ctx.all_styles_mut(|s| {
            for (style, size) in [(egui::TextStyle::Heading, 28.0), (egui::TextStyle::Body, 21.0),
                (egui::TextStyle::Button, 21.0), (egui::TextStyle::Small, 16.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
            s.spacing.item_spacing = Vec2::new(12.0, 12.0);
            s.spacing.button_padding = Vec2::new(14.0, 9.0);
            s.spacing.slider_width = 300.0;
            s.spacing.interact_size.y = 40.0;
        });
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, ui: UiState::default(),
            rects: Default::default() }
    }

    pub fn size_px(&self) -> (u32, u32) {
        self.size_px
    }

    /// The settings page shows the Mic tab (typed keys may go to its fields).
    pub fn mic_tab(&self) -> bool {
        self.ui.tab == SettingsTab::Mic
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
        let ui_state = &mut self.ui;
        let out = self.ctx.run_ui(input, |ui| {
            egui::Frame::central_panel(ui.style()).inner_margin(18.0).show(ui, |ui| match &state.connect {
                Some(c) => draw_connect(ui, state, c, ui_state, &mut actions, &mut rects),
                None => draw_settings(ui, state, ui_state, &mut actions, &mut rects),
            });
        });
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (actions, MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point })
    }
}

/// A button whose rect is kept (for tests) under `name`. True when clicked.
fn button(ui: &mut egui::Ui, rects: &mut Rects, name: &str, label: &str, selected: bool, size: Option<[f32; 2]>) -> bool {
    let b = egui::Button::selectable(selected, label);
    let r = match size {
        Some(s) => ui.add_sized(s, b),
        None => ui.add(b),
    };
    rects.insert(name.to_owned(), r.rect);
    r.clicked()
}

/// A row of tabs.
fn tabs<T: Copy + PartialEq>(ui: &mut egui::Ui, rects: &mut Rects, current: &mut T, names: &[(T, &str)]) {
    ui.horizontal(|ui| {
        for &(t, name) in names {
            let width = if names.len() > 4 { 135.0 } else { 150.0 };
            if button(ui, rects, &format!("tab {name}"), name, *current == t, Some([width, 40.0])) {
                *current = t;
            }
        }
    });
    ui.separator();
}

/// "label: [a] [b]": two choices, true for the first.
fn choice(ui: &mut egui::Ui, rects: &mut Rects, label: &str, names: [&str; 2], value: bool) -> Option<bool> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.add_sized([210.0, 36.0], egui::Label::new(label));
        for (name, v) in names.iter().zip([true, false]) {
            if button(ui, rects, name, name, value == v, None) && value != v {
                out = Some(v);
            }
        }
    });
    out
}

/// The keyboard layouts as a grid of buttons.
fn layout_grid(ui: &mut egui::Ui, rects: &mut Rects, s: &MenuState, actions: &mut Vec<Action>) {
    for row in s.layouts.chunks(4).enumerate() {
        ui.horizontal(|ui| {
            for (k, name) in row.1.iter().enumerate() {
                let i = row.0 * 4 + k;
                if button(ui, rects, name, name, s.layout == Some(i), Some([178.0, 40.0])) && s.layout != Some(i) {
                    actions.push(Action::Layout(i));
                }
            }
        });
    }
}

/// One row: the layout in use, with buttons to go to the one before or after (compact form of the grid).
fn layout_row(ui: &mut egui::Ui, rects: &mut Rects, s: &MenuState, actions: &mut Vec<Action>) {
    let n = s.layouts.len();
    if n == 0 {
        return;
    }
    ui.horizontal(|ui| {
        ui.add_sized([210.0, 36.0], egui::Label::new("Keyboard"));
        let i = s.layout.unwrap_or(0);
        if button(ui, rects, "Layout before", "\u{25c0}", false, Some([60.0, 40.0])) {
            actions.push(Action::Layout((i + n - 1) % n));
        }
        ui.add_sized([230.0, 36.0], egui::Label::new(s.layout.map_or("other", |i| s.layouts[i])));
        if button(ui, rects, "Layout after", "\u{25b6}", false, Some([60.0, 40.0])) {
            actions.push(Action::Layout((i + 1) % n));
        }
    });
}

fn draw_settings(ui: &mut egui::Ui, s: &MenuState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    ui.horizontal(|ui| {
        ui.heading("ScreenPane");
        ui.label(&s.status);
    });
    tabs(ui, rects, &mut st.tab, &[(SettingsTab::Display, "Display"), (SettingsTab::Mac, "Mac"),
        (SettingsTab::Mic, "Mic"), (SettingsTab::Input, "Input"), (SettingsTab::Debug, "Debug")]);
    match st.tab {
        SettingsTab::Display => {
            if let Some(v) = choice(ui, rects, "Background", ["Room", "Black"], s.passthrough) {
                actions.push(Action::Passthrough(v));
            }
            if let Some(v) = choice(ui, rects, "Screens", ["Two", "One"], s.dual) {
                actions.push(Action::Dual(v));
            }
            if let Some(v) = choice(ui, rects, "Resolution", ["Follows size", "Fixed"], s.dynamic_resolution) {
                actions.push(Action::DynamicResolution(v));
            }
            let mut slider = |ui: &mut egui::Ui, name: &str, value: f32, range: (f32, f32), steps: Option<[&str; 2]>,
                make: fn(f32) -> Action| {
                ui.horizontal(|ui| {
                    ui.add_sized([110.0, 36.0], egui::Label::new(name));
                    let mut v = value;
                    let r = ui.add(egui::Slider::new(&mut v, range.0..=range.1).suffix(" m").fixed_decimals(2));
                    rects.insert(name.to_owned(), r.rect);
                    if r.changed() {
                        actions.push(make(v));
                    }
                    if let Some([less, more]) = steps {
                        if button(ui, rects, less, less, false, None) {
                            actions.push(make((value / STEP).clamp(range.0, range.1)));
                        }
                        if button(ui, rects, more, more, false, None) {
                            actions.push(make((value * STEP).clamp(range.0, range.1)));
                        }
                    }
                });
            };
            slider(ui, "Size", s.width_m, WIDTH_M, Some(["Smaller", "Bigger"]), Action::Width);
            slider(ui, "Distance", s.distance_m, DISTANCE_M, Some(["Closer", "Farther"]), Action::Distance);
            slider(ui, "Height", s.height_m, HEIGHT_M, None, Action::Height);
            if s.dual {
                ui.horizontal(|ui| {
                    ui.add_sized([110.0, 36.0], egui::Label::new("Side angle"));
                    let now = s.side_angle_deg.unwrap_or(s.arc_angle_deg);
                    if button(ui, rects, "Angle auto", "Around me", s.side_angle_deg.is_none(), None)
                        && s.side_angle_deg.is_some() {
                        actions.push(Action::SideAngle(None));
                    }
                    if button(ui, rects, "Angle less", "Flatter", false, None) {
                        actions.push(Action::SideAngle(Some(((now / SIDE_STEP_DEG).round() - 1.0).max(0.0)
                            * SIDE_STEP_DEG)));
                    }
                    ui.add_sized([70.0, 36.0], egui::Label::new(format!("{now:.0}\u{b0}")));
                    if button(ui, rects, "Angle more", "Turn in", false, None) {
                        actions.push(Action::SideAngle(Some((((now / SIDE_STEP_DEG).round() + 1.0) * SIDE_STEP_DEG)
                            .min(MAX_SIDE_ANGLE_DEG))));
                    }
                });
            }
            ui.horizontal(|ui| {
                if button(ui, rects, "Recentre", "Recentre", false, None) {
                    actions.push(Action::Recentre);
                }
                ui.add_space(40.0);
                ui.label("Pointer");
                let c = s.cursor_scale;
                if button(ui, rects, "Pointer smaller", "Smaller", false, None) {
                    actions.push(Action::CursorScale((c / 1.25).clamp(CURSOR_SCALE.0, CURSOR_SCALE.1)));
                }
                if button(ui, rects, "Pointer bigger", "Bigger", false, None) {
                    actions.push(Action::CursorScale((c * 1.25).clamp(CURSOR_SCALE.0, CURSOR_SCALE.1)));
                }
            });
            ui.label(egui::RichText::new("Grip on a screen: move it. Grip + stick: distance and size.").small());
        }
        SettingsTab::Mac => {
            ui.label(&s.status);
            match s.curtain {
                Some(c) => {
                    if let Some(v) = choice(ui, rects, "Mac's own display", ["Curtain", "Show"], c) {
                        actions.push(Action::Curtain(v));
                    }
                    ui.label(egui::RichText::new("Show: the Mac's own display, keyboard and mouse work too.").small());
                    if let Some(m) = &s.mac_state {
                        ui.label(format!("The Mac says: {m}"));
                    }
                }
                None => {
                    ui.label("Curtain: only for a shared screen.");
                }
            }
            if let Some(v) = choice(ui, rects, "Stats panel", ["On", "Off"], s.stats_panel) {
                actions.push(Action::StatsPanel(v));
            }
            if button(ui, rects, "Disconnect", "Disconnect", false, None) {
                actions.push(Action::Disconnect);
            }
        }
        SettingsTab::Mic => draw_mic(ui, &s.mic, st, actions, rects),
        SettingsTab::Debug => {
            ui.label("The stats panel is in the Mac tab.");
            if let Some(v) = choice(ui, rects, "Log", ["Detailed", "Normal"], s.debug_log) {
                actions.push(Action::DebugLog(v));
            }
            ui.label(egui::RichText::new("Detailed: what each tile did every second, and the Wi-Fi link, in \
                ~/.local/state/screenpane. Applies at once.").small());
            if let Some(v) = choice(ui, rects, "Picture copy", ["Whole canvas", "Changed tiles"], s.full_canvas_copy) {
                actions.push(Action::FullCanvasCopy(v));
            }
            ui.label(egui::RichText::new("Whole canvas: the old way, more GPU time. Try it if parts of a screen \
                flicker with old pictures.").small());
            if let Some(v) = choice(ui, rects, "After a loss", ["Smear", "Freeze"], s.smear_after_loss) {
                actions.push(Action::SmearAfterLoss(v));
            }
            ui.label(egui::RichText::new("Freeze: a strip stops until the Mac sends a full picture. Smear: it keeps \
                moving, with damaged parts until then. Applies at once.").small());
        }
        SettingsTab::Input => {
            if let Some(v) = choice(ui, rects, "Scrolling", ["Normal", "Reversed"], !s.scroll_reverse) {
                actions.push(Action::ScrollReverse(!v));
            }
            ui.horizontal(|ui| {
                ui.add_sized([210.0, 36.0], egui::Label::new(format!("Scroll speed  x{:.2}", s.scroll_speed)));
                let v = s.scroll_speed;
                if button(ui, rects, "Scroll slower", "Slower", false, None) {
                    actions.push(Action::ScrollSpeed((v / 1.5).clamp(SCROLL_SPEED.0, SCROLL_SPEED.1)));
                }
                if button(ui, rects, "Scroll faster", "Faster", false, None) {
                    actions.push(Action::ScrollSpeed((v * 1.5).clamp(SCROLL_SPEED.0, SCROLL_SPEED.1)));
                }
            });
            ui.label("Keyboard layout (the keyboard plugged into the Frame):");
            layout_grid(ui, rects, s, actions);
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        if button(ui, rects, "Close menu", "Close menu", false, None) {
            actions.push(Action::Close);
        }
        if button(ui, rects, "Quit", "Quit", false, None) {
            actions.push(Action::Quit);
        }
    });
}

/// The Connect page: the Mac and password with an on-screen keyboard, saved Macs, and connection options.
fn draw_connect(ui: &mut egui::Ui, s: &MenuState, c: &ConnectState, st: &mut UiState, actions: &mut Vec<Action>,
    rects: &mut Rects) {
    ui.horizontal(|ui| {
        ui.heading("Connect to your Mac");
        if let Some(e) = &c.error {
            ui.colored_label(egui::Color32::from_rgb(255, 120, 100), e);
        }
    });
    tabs(ui, rects, &mut st.connect_tab, &[(ConnectTab::Mac, "Mac"), (ConnectTab::Saved, "Saved"),
        (ConnectTab::Options, "Options")]);
    match st.connect_tab {
        ConnectTab::Mac => {
            let dots = "\u{2022}".repeat(c.password_len);
            let pin_dots = "\u{2022}".repeat(c.pin_len);
            let password = if c.password_len == 0 && c.saved_password { "saved: type the PIN" } else { dots.as_str() };
            let mut fields = vec![(Field::Host, "Mac", c.host.as_str()), (Field::User, "Account", c.user.as_str()),
                (Field::Password, "Password", password)];
            if c.options.save_password || c.saved_password {
                fields.push((Field::Pin, "PIN", pin_dots.as_str()));
            }
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            if let Some(ip) = c.usb_mac.as_deref().filter(|ip| *ip != c.host.trim()) {
                ui.horizontal(|ui| {
                    ui.add_sized([120.0, 34.0], egui::Label::new("USB cable"));
                    if button(ui, rects, "Use USB", &format!("Use the Mac on the cable ({ip})"), false,
                        Some([600.0, 36.0])) {
                        actions.push(Action::UseUsbMac);
                    }
                });
            }
            for (field, label, text) in fields {
                ui.horizontal(|ui| {
                    ui.add_sized([120.0, 34.0], egui::Label::new(label));
                    let shown = if c.focus == field { format!("{text}|") } else { text.to_owned() };
                    if button(ui, rects, label, &shown, c.focus == field, Some([600.0, 36.0])) {
                        actions.push(Action::Focus(field));
                    }
                });
            }
            ui.add_space(4.0);
            let connect = if c.busy { "Connecting" } else { "Connect" };
            keyboard(ui, st, actions, rects, ("Connect", connect, !c.busy, Action::Connect));
        }
        ConnectTab::Saved => {
            if c.servers.is_empty() {
                ui.label("No saved Macs yet: a Mac is saved after it connects.");
            }
            for (i, (host, user)) in c.servers.iter().enumerate().take(8) {
                ui.horizontal(|ui| {
                    if button(ui, rects, &format!("server {i}"), &format!("{host}  ({user})"), false, Some([560.0, 40.0])) {
                        actions.push(Action::UseServer(i));
                        st.connect_tab = ConnectTab::Mac;
                    }
                    if button(ui, rects, &format!("forget {i}"), "Forget", false, None) {
                        actions.push(Action::ForgetServer(i));
                    }
                });
            }
        }
        ConnectTab::Options => {
            let o = c.options;
            let mut opt = |ui: &mut egui::Ui, label: &str, names: [&str; 2], value: bool, which: Opt| {
                if let Some(v) = choice(ui, rects, label, names, value) {
                    actions.push(Action::Option(which, v));
                }
            };
            opt(ui, "Session", ["Log in as me", "Share screen"], o.separate, Opt::Separate);
            if !o.separate {
                opt(ui, "Mac's own display", ["Curtain", "Show"], o.curtain, Opt::Curtain);
            }
            opt(ui, "Screens", ["Two", "One"], o.dual, Opt::Dual);
            opt(ui, "Resolution", ["Follows size", "Fixed"], o.dynamic_resolution, Opt::DynamicResolution);
            opt(ui, "Sound", ["On", "Off"], o.audio, Opt::Audio);
            opt(ui, "Save password", ["With a PIN", "No"], o.save_password, Opt::SavePassword);
            ui.label(egui::RichText::new("The PIN encrypts the saved password. Use 6 or more characters: a short PIN \
                is easy to guess for someone who copies the file.").small());
            layout_row(ui, rects, s, actions);
        }
    }
    ui.separator();
    if button(ui, rects, "Quit", "Quit", false, None) {
        actions.push(Action::Quit);
    }
}

/// The on-screen keyboard, with a last button (name for tests, label, enabled, what it does).
fn keyboard(ui: &mut egui::Ui, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects,
    last: (&str, &str, bool, Action)) {
    let rows: [&str; 4] = if st.symbols {
        ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~\u{20ac}\u{a3}\u{a7}"]
    } else {
        ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"]
    };
    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
    for row in rows {
        ui.horizontal(|ui| {
            for ch in row.chars() {
                let ch = if st.shift { ch.to_uppercase().next().unwrap_or(ch) } else { ch };
                if button(ui, rects, &format!("key {ch}"), &ch.to_string(), false, Some([64.0, 40.0])) {
                    actions.push(Action::Key(TextKey::Char(ch)));
                    st.shift = false;
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if button(ui, rects, "Shift", "Shift", st.shift, Some([90.0, 40.0])) {
            st.shift = !st.shift;
        }
        let sym = if st.symbols { "abc" } else { "#+=" };
        if button(ui, rects, sym, sym, false, Some([80.0, 40.0])) {
            st.symbols = !st.symbols;
        }
        if button(ui, rects, "space", "space", false, Some([190.0, 40.0])) {
            actions.push(Action::Key(TextKey::Char(' ')));
        }
        if button(ui, rects, "\u{232b}", "\u{232b}", false, Some([80.0, 40.0])) {
            actions.push(Action::Key(TextKey::Backspace));
        }
        if button(ui, rects, "Next", "Next", false, Some([90.0, 40.0])) {
            actions.push(Action::Key(TextKey::Tab));
        }
        let (name, label, enabled, action) = last;
        ui.add_enabled_ui(enabled, |ui| {
            if button(ui, rects, name, label, false, Some([150.0, 40.0])) {
                actions.push(action);
            }
        });
    });
}

/// A text field of the Mic tab: a button that shows the text and takes the focus, and maybe a button after it.
#[allow(clippy::too_many_arguments)]
fn mic_field(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, field: MicField, label: &str,
    text: &str, focused: bool, after: Option<(&str, Action)>) {
    ui.horizontal(|ui| {
        ui.add_sized([120.0, 34.0], egui::Label::new(label));
        let shown = if focused { format!("{text}|") } else { text.to_owned() };
        if button(ui, rects, label, &shown, focused, Some([420.0, 36.0])) {
            actions.push(Action::MicFocus(field));
        }
        if let Some((name, action)) = after
            && button(ui, rects, name, name, false, Some([190.0, 36.0]))
        {
            actions.push(action);
        }
    });
}

fn draw_mic(ui: &mut egui::Ui, m: &MicState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    let note = |ui: &mut egui::Ui, text: &str| ui.label(egui::RichText::new(text).small());
    if let Some(v) = choice(ui, rects, "Microphone to the Mac", ["On", "Off"], m.enabled) {
        actions.push(Action::Mic(v));
    }
    // With the keyboard shown there is no room for the status line, and the panel says what to do.
    if !matches!(m.panel, MicPanel::Code { .. } | MicPanel::Locked { .. }) {
        ui.label(&m.status);
    }
    if let Some(e) = &m.error {
        ui.colored_label(egui::Color32::from_rgb(255, 120, 100), e);
    }
    let cancel = |ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>| {
        if button(ui, rects, "Cancel pairing", "Cancel pairing", false, None) {
            actions.push(Action::MicCancel);
        }
    };
    match &m.panel {
        MicPanel::NoMac => {}
        MicPanel::Unpaired => {
            if button(ui, rects, "Pair", "Pair with this Mac", false, None) {
                actions.push(Action::MicPair);
            }
            note(ui, "Needs the Remote Mic app, running on the Mac. Pairing is done once.");
        }
        MicPanel::Waiting => {
            ui.label("Click Allow on the Mac, in the Remote Mic window.");
            cancel(ui, rects, actions);
        }
        MicPanel::Working(what) => {
            ui.label(what);
            cancel(ui, rects, actions);
        }
        MicPanel::Code { code, pin_len, focus } => {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            note(ui, "Type the code the Mac shows. A PIN saves the pairing; without one it is forgotten when \
                ScreenPane closes. Use 6 or more characters.");
            mic_field(ui, rects, actions, MicField::Code, "Code", code, *focus == MicField::Code,
                Some(("Cancel pairing", Action::MicCancel)));
            let dots = "\u{2022}".repeat(*pin_len);
            mic_field(ui, rects, actions, MicField::Pin, "PIN", &dots, *focus == MicField::Pin, None);
            keyboard(ui, st, actions, rects, ("Confirm", "Confirm", true, Action::MicConfirm));
        }
        MicPanel::Locked { pin_len } => {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            let dots = "\u{2022}".repeat(*pin_len);
            ui.label("Type the PIN to use the saved pairing.");
            mic_field(ui, rects, actions, MicField::Pin, "PIN", &dots, true,
                Some(("Forget pairing", Action::MicForget)));
            keyboard(ui, st, actions, rects, ("Unlock", "Unlock", true, Action::MicUnlock));
        }
        MicPanel::Paired => {
            note(ui, "The microphone is recorded only while this is On, you are connected, and the Mac answers.");
            ui.horizontal(|ui| {
                if button(ui, rects, "Pair again", "Pair again", false, None) {
                    actions.push(Action::MicPair);
                }
                if button(ui, rects, "Forget pairing", "Forget pairing", false, None) {
                    actions.push(Action::MicForget);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUTS: [&str; 6] = ["US", "US (Mac)", "Portugal", "Portugal (Mac)", "UK", "UK (Mac)"];
    /// The app's menu size (apps/screenpane/src/xr.rs, MENU_PX).
    const SIZE: (u32, u32) = (1200, 1080);

    fn state() -> MenuState {
        MenuState { status: "test".into(), passthrough: true, curtain: Some(true), dual: false,
            dynamic_resolution: false, width_m: 1.8, distance_m: 1.5, height_m: 0.0, side_angle_deg: None,
            arc_angle_deg: 62.5, cursor_scale: 2.0,
            scroll_speed: 1.0, scroll_reverse: false, stats_panel: false, debug_log: false, full_canvas_copy: false, smear_after_loss: false,
            mac_state: Some("curtain on, it can be changed".into()),
            layouts: LAYOUTS.to_vec(),
            layout: Some(0), connect: None, mic: MicState::default() }
    }

    fn connect_state() -> MenuState {
        MenuState { connect: Some(ConnectState { host: "mac.local".into(), user: "me".into(), password_len: 3,
            pin_len: 0, saved_password: false,
            focus: Field::Password, error: Some("wrong password".into()), busy: false,
            servers: vec![("mac.local".into(), "me".into()), ("mini.local".into(), "you".into())],
            options: ConnectOptions { separate: false, curtain: true, dual: false, dynamic_resolution: false,
                audio: true, save_password: true }, usb_mac: None }), ..state() }
    }

    fn run(m: &mut Menu, s: &MenuState, at: Option<(f32, f32)>, pressed: bool) -> Vec<Action> {
        let (a, out) = m.frame(s, at, pressed, 0.016);
        out.discard();
        a
    }

    /// Clicks the widget `name`: aim, press, release, then one more frame so the menu shows the result. Returns
    /// the actions.
    fn click(m: &mut Menu, s: &MenuState, name: &str) -> Vec<Action> {
        let r = *m.rects.get(name).unwrap_or_else(|| panic!("no widget {name:?}"));
        let size = m.size_points();
        let uv = (r.center().x / size.x, r.center().y / size.y);
        run(m, s, Some(uv), false);
        run(m, s, Some(uv), true);
        let a = run(m, s, Some(uv), false);
        run(m, s, None, false);
        a
    }

    fn fits(m: &Menu) {
        let size = m.size_points();
        for (name, r) in &m.rects {
            assert!(r.max.x <= size.x && r.max.y <= size.y, "{name} fits in the menu: {r:?}");
        }
    }

    #[test]
    fn display_tab_buttons_give_actions() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        let (a, out) = m.frame(&s, None, false, 0.016);
        assert!(a.is_empty());
        assert!(!out.primitives.is_empty(), "the menu draws something");
        assert!(!out.textures_delta.set.is_empty(), "the font texture comes with the first frame");
        out.discard();
        fits(&m);
        assert_eq!(click(&mut m, &s, "Black"), vec![Action::Passthrough(false)]);
        assert_eq!(click(&mut m, &s, "Two"), vec![Action::Dual(true)]);
        assert_eq!(click(&mut m, &s, "Bigger"), vec![Action::Width(1.8 * STEP)]);
        assert_eq!(click(&mut m, &s, "Closer"), vec![Action::Distance(1.5 / STEP)]);
        assert_eq!(click(&mut m, &s, "Recentre"), vec![Action::Recentre]);
        let mut two = state();
        two.dual = true;
        run(&mut m, &two, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &two, "Angle less"), vec![Action::SideAngle(Some(50.0))], "from the arc's 62.5");
        assert_eq!(click(&mut m, &two, "Angle more"), vec![Action::SideAngle(Some(70.0))]);
        assert_eq!(click(&mut m, &two, "Angle auto"), vec![], "already on the arc");
        two.side_angle_deg = Some(90.0);
        run(&mut m, &two, None, false);
        assert_eq!(click(&mut m, &two, "Angle more"), vec![Action::SideAngle(Some(90.0))], "at most 90");
        assert_eq!(click(&mut m, &two, "Angle auto"), vec![Action::SideAngle(None)]);
        run(&mut m, &s, None, false);
        assert_eq!(click(&mut m, &s, "Pointer bigger"), vec![Action::CursorScale(2.5)]);
        assert_eq!(click(&mut m, &s, "Quit"), vec![Action::Quit]);
        assert_eq!(click(&mut m, &s, "Room"), vec![], "already chosen: no action");
    }

    #[test]
    fn mac_and_keyboard_tabs() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        assert_eq!(click(&mut m, &s, "tab Mac"), vec![]);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Show"), vec![Action::Curtain(false)]);
        assert_eq!(click(&mut m, &s, "On"), vec![Action::StatsPanel(true)]);
        assert_eq!(click(&mut m, &s, "Disconnect"), vec![Action::Disconnect]);
        assert_eq!(click(&mut m, &s, "tab Input"), vec![]);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Reversed"), vec![Action::ScrollReverse(true)]);
        assert_eq!(click(&mut m, &s, "Scroll faster"), vec![Action::ScrollSpeed(1.5)]);
        assert_eq!(click(&mut m, &s, "Portugal (Mac)"), vec![Action::Layout(3)]);
        assert_eq!(click(&mut m, &s, "US"), vec![], "already in use");
        assert_eq!(click(&mut m, &s, "tab Debug"), vec![]);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Detailed"), vec![Action::DebugLog(true)]);
        assert_eq!(click(&mut m, &s, "Whole canvas"), vec![Action::FullCanvasCopy(true)]);
        assert_eq!(click(&mut m, &s, "Changed tiles"), vec![], "already in use");
        assert_eq!(click(&mut m, &s, "Smear"), vec![Action::SmearAfterLoss(true)]);
        assert_eq!(click(&mut m, &s, "Freeze"), vec![], "already in use");
    }

    #[test]
    fn mic_tab_pairs_types_and_unlocks() {
        let mut m = Menu::new(SIZE, 1.5);
        let with = |panel: MicPanel, enabled: bool| MenuState {
            mic: MicState { enabled, status: "Off.".into(), panel, error: Some("wrong PIN".into()) }, ..state() };
        let unpaired = with(MicPanel::Unpaired, false);
        run(&mut m, &unpaired, None, false);
        assert!(!m.mic_tab());
        click(&mut m, &unpaired, "tab Mic");
        assert!(m.mic_tab());
        fits(&m);
        assert_eq!(click(&mut m, &unpaired, "On"), vec![Action::Mic(true)]);
        assert_eq!(click(&mut m, &unpaired, "Pair"), vec![Action::MicPair]);
        let waiting = with(MicPanel::Waiting, true);
        run(&mut m, &waiting, None, false);
        assert_eq!(click(&mut m, &waiting, "Cancel pairing"), vec![Action::MicCancel]);
        let code = with(MicPanel::Code { code: "abcd".into(), pin_len: 2, focus: MicField::Code }, true);
        run(&mut m, &code, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &code, "key q"), vec![Action::Key(TextKey::Char('q'))]);
        assert_eq!(click(&mut m, &code, "PIN"), vec![Action::MicFocus(MicField::Pin)]);
        assert_eq!(click(&mut m, &code, "Confirm"), vec![Action::MicConfirm]);
        assert_eq!(click(&mut m, &code, "Cancel pairing"), vec![Action::MicCancel]);
        let locked = with(MicPanel::Locked { pin_len: 0 }, true);
        run(&mut m, &locked, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &locked, "Unlock"), vec![Action::MicUnlock]);
        assert_eq!(click(&mut m, &locked, "Forget pairing"), vec![Action::MicForget]);
        let paired = with(MicPanel::Paired, true);
        run(&mut m, &paired, None, false);
        assert_eq!(click(&mut m, &paired, "Off"), vec![Action::Mic(false)]);
        assert_eq!(click(&mut m, &paired, "Pair again"), vec![Action::MicPair]);
    }

    #[test]
    fn no_curtain_choice_without_a_shared_session() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = MenuState { curtain: None, ..state() };
        run(&mut m, &s, None, false);
        click(&mut m, &s, "tab Mac");
        assert!(!m.rects.contains_key("Show"));
    }

    #[test]
    fn dragging_the_size_slider_changes_the_size() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        let r = m.rects["Size"];
        let size = m.size_points();
        let at = |x: f32| Some((x / size.x, r.center().y / size.y));
        run(&mut m, &s, at(r.left() + 20.0), false);
        run(&mut m, &s, at(r.left() + 20.0), true);
        let a = run(&mut m, &s, at(r.right() - 100.0), true);
        let width = a.iter().find_map(|a| if let Action::Width(w) = a { Some(*w) } else { None });
        assert!(width.is_some_and(|w| w > 1.8), "{a:?}");
    }

    #[test]
    fn connect_page_types_and_connects() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = connect_state();
        run(&mut m, &s, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &s, "key q"), vec![Action::Key(TextKey::Char('q'))]);
        assert_eq!(click(&mut m, &s, "Shift"), vec![]);
        assert_eq!(click(&mut m, &s, "key Q"), vec![Action::Key(TextKey::Char('Q'))], "Shift: upper case");
        assert_eq!(click(&mut m, &s, "key w"), vec![Action::Key(TextKey::Char('w'))], "Shift was for one key");
        assert_eq!(click(&mut m, &s, "#+="), vec![]);
        assert_eq!(click(&mut m, &s, "key @"), vec![Action::Key(TextKey::Char('@'))]);
        assert_eq!(click(&mut m, &s, "\u{232b}"), vec![Action::Key(TextKey::Backspace)]);
        assert_eq!(click(&mut m, &s, "Account"), vec![Action::Focus(Field::User)]);
        assert_eq!(click(&mut m, &s, "PIN"), vec![Action::Focus(Field::Pin)], "save password on: a PIN field");
        assert_eq!(click(&mut m, &s, "Connect"), vec![Action::Connect]);
    }

    #[test]
    fn connect_page_offers_the_mac_on_the_usb_cable() {
        let mut m = Menu::new(SIZE, 1.5);
        let mut s = connect_state();
        if let Some(c) = s.connect.as_mut() {
            c.usb_mac = Some("10.86.200.234".into());
        }
        run(&mut m, &s, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Use USB"), vec![Action::UseUsbMac]);
        assert_eq!(click(&mut m, &s, "Connect"), vec![Action::Connect], "the rest still fits");
    }

    #[test]
    fn connect_page_saved_macs_and_options() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = connect_state();
        run(&mut m, &s, None, false);
        click(&mut m, &s, "tab Saved");
        fits(&m);
        assert_eq!(click(&mut m, &s, "forget 1"), vec![Action::ForgetServer(1)]);
        assert_eq!(click(&mut m, &s, "server 1"), vec![Action::UseServer(1)]);
        assert!(m.rects.contains_key("Password"), "choosing a saved Mac goes back to the Mac tab");
        click(&mut m, &s, "tab Options");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Log in as me"), vec![Action::Option(Opt::Separate, true)]);
        assert_eq!(click(&mut m, &s, "Show"), vec![Action::Option(Opt::Curtain, false)]);
        assert_eq!(click(&mut m, &s, "Off"), vec![Action::Option(Opt::Audio, false)]);
        assert_eq!(click(&mut m, &s, "No"), vec![Action::Option(Opt::SavePassword, false)]);
        assert_eq!(click(&mut m, &s, "Layout after"), vec![Action::Layout(1)]);
        assert_eq!(click(&mut m, &s, "Layout before"), vec![Action::Layout(5)], "wraps around");
    }

    #[test]
    fn busy_connect_page_cannot_connect_again() {
        let mut m = Menu::new(SIZE, 1.5);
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
