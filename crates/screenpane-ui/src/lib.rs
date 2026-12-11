// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-ui: the menu in XR (ADR 0004), built with egui. No Vulkan or OpenXR here: the app gives the pointer
//! (where the controller ray hits the menu panel, and the trigger), this crate gives back the actions and egui's
//! output, which `screenpane-render` draws into the menu's swapchain image.
//!
//! Before a session (`MenuState::connect`): the Macs page (saved profiles), a profile's login page (password or
//! PIN), the profile editor (the Mac, and the options kept with it), and the app settings. During a session: Screens,
//! Macs, Microphone and App settings. A navigation list on the left chooses the page, as in SteamVR's menus. Every
//! choice has a line of help under it.

pub mod dashboard;
pub mod keyboard;
pub mod stats;

use egui::{Color32, CornerRadius, Pos2, Rect, RichText, Stroke, Vec2};

/// Size of the Mac's virtual display, in points. Two pixels per point while that fits 3840x2160 (the most the
/// Frame can decode), else one. The same list as in bismon (`shellhop` ADR 0065).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resolution {
    P720,
    P900,
    /// Apple's size.
    #[default]
    P1080,
    P1440,
}

impl Resolution {
    pub const ALL: [Self; 4] = [Self::P720, Self::P900, Self::P1080, Self::P1440];

    pub fn points(self) -> (u32, u32) {
        match self {
            Self::P720 => (1280, 720),
            Self::P900 => (1440, 900),
            Self::P1080 => (1920, 1080),
            Self::P1440 => (2560, 1440),
        }
    }

    /// Pixels per point.
    pub fn scale(self) -> u32 {
        if self.points().0 * 2 <= 3840 { 2 } else { 1 }
    }
}

impl std::fmt::Display for Resolution {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (w, h) = self.points();
        write!(f, "{w}x{h}")
    }
}

impl std::str::FromStr for Resolution {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|r| r.to_string() == s)
            .ok_or_else(|| format!("expected one of {}", Self::ALL.map(|r| r.to_string()).join(", ")))
    }
}

/// What the menu shows: the current settings.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuState {
    /// One line about the connection (host, pictures per second).
    pub status: String,
    pub dual: bool,
    pub resolution: Resolution,
    /// Width of one screen, distance and height, metres.
    pub width_m: f32,
    pub distance_m: f32,
    pub height_m: f32,
    /// Two screens: the angle of the second one to the first (degrees), None for the arc around the user; and
    /// the arc's angle, shown while on the arc.
    pub side_angle_deg: Option<f32>,
    pub arc_angle_deg: f32,
    /// How much the screens curve, 0 (flat) to 1 (a circle around the user).
    pub curve: f32,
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
    /// Measurements are on: frame times, power and the Wi-Fi link each second (log line and the Frame's file).
    pub measure: bool,
    /// The Macs send 30 pictures a second (else 60).
    pub mac_fps_30: bool,
    /// Scrolling (stick and mouse wheel): speed factor (1 = default) and reversed direction.
    pub scroll_speed: f32,
    pub scroll_reverse: bool,
    /// Keyboard layouts to offer (labels) and the one in use (None: not in the list).
    pub layouts: Vec<&'static str>,
    pub layout: Option<usize>,
    /// Some: no session yet; show the Macs, login and profile pages instead of the session settings.
    pub connect: Option<ConnectState>,
    /// The microphone to the Mac (the Mic tab).
    pub mic: MicState,
    /// The Macs in this session, left to right (screens of Mac 1 first).
    pub macs: Vec<MacLine>,
    /// Another Mac can be added (fewer than 2 Macs, and one more fits on the canvas).
    pub can_add_mac: bool,
    /// The keyboard panel (keys typed into the Mac) is shown: the bottom bar's Keyboard button shows or hides it.
    pub keyboard_panel: bool,
}

/// Modifier keys held for one key of the Mac keyboard (Option is Alt on a PC keyboard, Cmd is Super).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub shift: bool,
    pub ctrl: bool,
    pub option: bool,
    pub cmd: bool,
}

impl KeyMods {
    /// Ctrl, Option or Cmd is on: a physical keyboard then sends the key's plain symbol (Cmd+C sends `c`).
    pub fn shortcut(self) -> bool { self.ctrl || self.option || self.cmd }
}

/// One connected Mac, for the Mac tab.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacLine {
    /// The profile name or host.
    pub name: String,
    /// A few words: "connected", "reconnecting", "connecting", plus the Mac's own state if known.
    pub state: String,
    /// The Mac's display is above 4K and the Frame cannot decode it: what to do (shown in red in the Mac tab).
    pub warning: Option<String>,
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

/// A text field of the login page and the profile editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The profile's name.
    Name,
    Host,
    User,
    Password,
    /// The PIN that encrypts a saved password (ADR 0008).
    Pin,
}

/// A profile's options: they apply when connecting, and are saved with the profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConnectOptions {
    /// Log in to a session of your own (else: share the screen of the user at the Mac).
    pub separate: bool,
    pub dual: bool,
    pub resolution: Resolution,
    pub audio: bool,
    /// The microphone goes to the Mac (needs the Remote Mic app there).
    pub mic: bool,
    /// Two screens: the second one's angle (degrees), None for the arc.
    pub side_angle_deg: Option<f32>,
    /// Save the password, encrypted with the PIN, after the Mac accepts it.
    pub save_password: bool,
}

/// One option of `ConnectOptions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opt {
    Separate,
    Dual,
    Audio,
    Mic,
    SavePassword,
}

/// A saved profile, as the Macs page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileCard {
    pub name: String,
    pub host: String,
    pub user: String,
    /// A few words about its options ("Two screens, shared screen").
    pub summary: String,
    /// Its password is saved: the PIN alone connects.
    pub saved_password: bool,
}

/// What the pages before a session show. The password reaches the menu only while the user asked to see it.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectState {
    /// The profile in the form (login page, editor).
    pub name: String,
    pub host: String,
    pub user: String,
    pub password_len: usize,
    /// The password, only while "Show" is on.
    pub password_shown: Option<Shown>,
    pub pin_len: usize,
    /// A password is saved for this Mac and account: the PIN alone connects.
    pub saved_password: bool,
    pub focus: Field,
    /// Why the last try failed (for example a wrong password).
    pub error: Option<String>,
    /// A connection is being made.
    pub busy: bool,
    /// Saved profiles, most recently used first.
    pub profiles: Vec<ProfileCard>,
    /// The saved profile in the form; None: a new one.
    pub profile: Option<usize>,
    pub options: ConnectOptions,
    /// The address of a computer on the Frame's USB cable network, when that link is up.
    pub usb_mac: Option<String>,
    /// The Macs page was opened to add a Mac to the running session (not the first connection).
    pub adding: bool,
}

/// The password while "Show" is on. Its `Debug` output hides the text, so a log line cannot leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct Shown(pub String);

impl std::fmt::Debug for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Shown(..)") }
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
    /// The field after this one (Tab): the editor's fields, then the login page's.
    pub fn next(self) -> Field {
        match self {
            Field::Name => Field::Host,
            Field::Host => Field::User,
            Field::User => Field::Name,
            Field::Password => Field::Pin,
            Field::Pin => Field::Password,
        }
    }
}

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Dual(bool),
    Resolution(Resolution),
    /// The resolution on the Options page of a profile.
    ResolutionOption(Resolution),
    Width(f32),
    Distance(f32),
    Height(f32),
    /// The second screen's angle to the first (degrees), or None for the arc. Before a session: the profile's.
    SideAngle(Option<f32>),
    /// How much the screens curve: 0 (flat), 0.5 (slight) or 1 (around me).
    Curve(f32),
    CursorScale(f32),
    StatsPanel(bool),
    DebugLog(bool),
    FullCanvasCopy(bool),
    SmearAfterLoss(bool),
    Measure(bool),
    MacFps30(bool),
    ScrollSpeed(f32),
    ScrollReverse(bool),
    Recentre,
    /// Keyboard layout: index in `MenuState::layouts`.
    Layout(usize),
    /// Back to the Macs page.
    Disconnect,
    /// Mac tab: open the Macs page to add another Mac to the session.
    AddMac,
    /// Mac tab: end the session with Mac `i` only (the others stay).
    DisconnectMac(usize),
    /// Macs or Login page while adding: back to the session menu without adding.
    CancelAdd,
    Close,
    Quit,
    /// A field was chosen, or a key typed into the chosen field.
    Focus(Field),
    Key(TextKey),
    Connect,
    /// Show the password as text (or dots again).
    ShowPassword(bool),
    /// Macs page: log in with profile `i`; edit it; a new profile; a new one for the computer on the USB cable.
    OpenProfile(usize),
    EditProfile(usize),
    NewProfile,
    NewCableProfile,
    /// Editor: save the profile in the form; delete saved profile `i` (and its saved password).
    SaveProfile,
    DeleteProfile(usize),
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
    /// Show (true) or hide the keyboard panel.
    MacKeyboard(bool),
    /// A key of the Mac keyboard: an X11 keysym, as a physical keyboard would send it (the character a key makes
    /// with Shift: `A`, `@`; the plain key for a shortcut: `c` for Cmd+C), and the modifiers to hold with it.
    MacKey { keysym: u32, mods: KeyMods },
    /// One key event for the Mac, as it is (down or up): for the Mac's own keys (`keyboard::VENDOR_*`, a down
    /// only, as Apple's Screen Sharing sends them) and for Command held through the app switcher.
    MacKeyEvent { down: bool, keysym: u32 },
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
/// At most this many profile cards on the Macs page.
pub const MAX_CARDS: usize = 6;

/// Colours, from the Steam Frame's own menus (user's screenshots, 2026-12-11): neutral dark greys, a navigation list on
/// the left whose chosen line has a blue ribbon and a darker shade, buttons drawn as outlines that fill with grey under
/// the ray, and Steam's blue for the main action and the chosen option.
pub(crate) const ACCENT: Color32 = Color32::from_rgb(26, 159, 255);
const ACCENT_DARK: Color32 = Color32::from_rgb(26, 112, 200);
const ERROR: Color32 = Color32::from_rgb(255, 120, 100);
const HELP: Color32 = Color32::from_rgb(160, 164, 170);
/// A raised part of a page (a profile card, a Mac's row).
const CARD: Color32 = Color32::from_rgb(40, 42, 46);
/// The page, and the navigation list on its left.
const PANEL: Color32 = Color32::from_rgb(28, 29, 32);
const NAV: Color32 = Color32::from_rgb(40, 42, 46);
/// The chosen line of the navigation list, and a line under the ray.
const NAV_CHOSEN: Color32 = Color32::from_rgb(24, 25, 28);
const NAV_HOVER: Color32 = Color32::from_rgb(64, 67, 73);
/// Buttons: an outline at rest; filled with grey under the ray.
const OUTLINE: Color32 = Color32::from_rgb(118, 122, 130);
const BUTTON_HOVER: Color32 = Color32::from_rgb(60, 63, 69);
/// Width of the navigation list, points.
const NAV_W: f32 = 230.0;
/// The strip under the panel with the move bar (as in SteamVR), points. It is part of the menu image, transparent
/// except the bar.
pub const MOVE_STRIP: f32 = 44.0;
const POINTER: Color32 = Color32::from_rgb(255, 255, 255);

/// The page before a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Macs,
    Login,
    Edit,
    App,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum EditTab {
    #[default]
    Mac,
    Options,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AppTab {
    #[default]
    View,
    Input,
    Debug,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SettingsTab {
    #[default]
    Screens,
    Mac,
    Mic,
    App,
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
    /// The trigger was pressed on the move bar and is still held: the app moves the panel with the ray.
    moving: bool,
    ui: UiState,
    /// Where each named widget was in the last frame (points), for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    rects: Rects,
}

/// The menu's own state: pages, tabs and the on-screen keyboard (Shift for one key, the symbols page, letters for
/// a PIN).
#[derive(Clone, Copy, Debug, Default)]
struct UiState {
    page: Page,
    edit_tab: EditTab,
    app_tab: AppTab,
    tab: SettingsTab,
    shift: bool,
    symbols: bool,
    /// The full keyboard for a PIN (else the number pad).
    pin_letters: bool,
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

/// The dark look of the menu and the keyboard panel, as in the Steam Frame's menus: buttons are outlines, filled with
/// grey under the ray (the panels are aimed at with a controller ray, so the hover must be clear).
pub(crate) fn set_visuals(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.selection.bg_fill = ACCENT_DARK;
    // Also the text colour of a chosen button: white on the blue.
    v.selection.stroke = Stroke::new(1.5, Color32::WHITE);
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(18, 19, 21);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(6);
    }
    // At rest: only the outline (`bg_fill` is still used by slider rails).
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_fill = BUTTON_HOVER;
    v.widgets.inactive.bg_stroke = Stroke::new(1.5, OUTLINE);
    v.widgets.hovered.weak_bg_fill = BUTTON_HOVER;
    v.widgets.hovered.bg_fill = BUTTON_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.5, Color32::from_rgb(190, 194, 200));
    v.widgets.active.weak_bg_fill = Color32::from_rgb(80, 84, 92);
    v.widgets.active.bg_fill = Color32::from_rgb(80, 84, 92);
    v.widgets.active.bg_stroke = Stroke::new(1.5, Color32::WHITE);
    ctx.set_visuals(v);
}

/// The pointer events egui needs when the ray moves to `pos` (points) or the trigger changes. `prev` and
/// `was_pressed` are kept by the caller between frames.
pub(crate) fn pointer_events(prev: &mut Option<Pos2>, was_pressed: &mut bool, pos: Option<Pos2>, pressed: bool)
    -> Vec<egui::Event> {
    let mut events = Vec::new();
    match pos {
        Some(p) => {
            if *prev != Some(p) {
                events.push(egui::Event::PointerMoved(p));
            }
            if pressed != *was_pressed {
                events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed,
                    modifiers: Default::default() });
            }
        }
        None if prev.is_some() => {
            if *was_pressed {
                let p = prev.unwrap_or_default();
                events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary,
                    pressed: false, modifiers: Default::default() });
            }
            events.push(egui::Event::PointerGone);
        }
        None => {}
    }
    *prev = pos;
    *was_pressed = pressed && pos.is_some();
    events
}

/// A dot where the ray hits a panel (bigger while the trigger is held).
pub(crate) fn pointer_dot(ctx: &egui::Context, pos: Pos2, pressed: bool) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("pointer")));
    let r = if pressed { 9.0 } else { 7.0 };
    painter.circle(pos, r, POINTER, Stroke::new(2.5, Color32::from_rgb(20, 20, 20)));
}

impl Menu {
    /// A menu drawn into an image of `size_px` pixels, at `pixels_per_point`.
    pub fn new(size_px: (u32, u32), pixels_per_point: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        set_visuals(&ctx);
        // Larger text and targets than on a desktop: the menu is aimed at with a controller ray.
        ctx.all_styles_mut(|s| {
            for (style, size) in [(egui::TextStyle::Heading, 28.0), (egui::TextStyle::Body, 20.0),
                (egui::TextStyle::Button, 20.0), (egui::TextStyle::Small, 15.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
            s.spacing.item_spacing = Vec2::new(10.0, 10.0);
            s.spacing.button_padding = Vec2::new(14.0, 8.0);
            s.spacing.slider_width = 260.0;
            s.spacing.interact_size.y = 40.0;
        });
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, moving: false,
            ui: UiState::default(), rects: Default::default() }
    }

    pub fn size_px(&self) -> (u32, u32) {
        self.size_px
    }

    /// True while the trigger, pressed on the move bar under the panel, is held: the app moves the panel with the
    /// ray until it is let go.
    pub fn moving(&self) -> bool {
        self.moving
    }

    /// The session settings show the Mic tab (typed keys may go to its fields).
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
        let pos = pointer.map(|(u, v)| Pos2::new(u * size.x, v * size.y));
        let events = pointer_events(&mut self.pointer, &mut self.pressed, pos, pressed);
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
        let pressed_now = self.pressed;
        let mut moving = false;
        let out = self.ctx.run_ui(input, |ui| {
            // The panel above the move strip: the navigation list on the left (as in SteamVR), the page on the
            // right.
            let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(size.x, size.y - MOVE_STRIP));
            let nav = Rect::from_min_size(Pos2::ZERO, Vec2::new(NAV_W, panel.height()));
            ui.painter().rect_filled(panel, 14.0, PANEL);
            ui.painter().rect_filled(nav, CornerRadius { nw: 14, ne: 0, sw: 14, se: 0 }, NAV);
            ui.scope_builder(egui::UiBuilder::new().max_rect(nav), |ui| {
                draw_nav(ui, state, ui_state, &mut actions, &mut rects);
            });
            // The page is the rest of the panel (less the margin): the bottom bar goes to its bottom.
            let page = Rect::from_min_max(Pos2::new(NAV_W + 18.0, 18.0), panel.max - Vec2::splat(18.0));
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("page_rect"), page));
            ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| match &state.connect {
                Some(c) => draw_before_session(ui, state, c, ui_state, &mut actions, &mut rects),
                None => draw_session(ui, state, ui_state, &mut actions, &mut rects),
            });
            moving = move_bar(ui, &mut rects, Rect::from_min_max(Pos2::new(0.0, panel.bottom()), size.to_pos2()));
            // The pointer: a dot where the ray hits the menu.
            if let Some(p) = pos {
                pointer_dot(ui.ctx(), p, pressed_now);
            }
        });
        self.moving = moving;
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (actions, MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point })
    }
}

/// The move bar in `strip` (under the panel, as in SteamVR): a pill, lighter under the ray, blue while held. True
/// while the trigger pressed on it is held. Its target is bigger than the pill (aimed with a ray).
fn move_bar(ui: &mut egui::Ui, rects: &mut Rects, strip: Rect) -> bool {
    let target = Rect::from_center_size(strip.center(), Vec2::new(320.0, strip.height()));
    let resp = ui.interact(target, egui::Id::new("move bar"), egui::Sense::click_and_drag());
    rects.insert("move bar".into(), target);
    let held = resp.is_pointer_button_down_on();
    let (fill, w) = if held {
        (ACCENT, 240.0)
    } else if resp.hovered() {
        (Color32::from_rgb(210, 214, 220), 240.0)
    } else {
        (Color32::from_rgb(130, 134, 142), 200.0)
    };
    ui.painter().rect_filled(Rect::from_center_size(strip.center(), Vec2::new(w, 12.0)), 6.0, fill);
    held
}

/// One line of the navigation list: the chosen line has a blue ribbon on its left and a darker shade; a line under
/// the ray is lighter. Its rect is kept under `name`. True when clicked.
fn nav_item(ui: &mut egui::Ui, rects: &mut Rects, name: &str, label: &str, chosen: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(NAV_W, 50.0), egui::Sense::click());
    let p = ui.painter();
    if chosen {
        p.rect_filled(r, 0.0, NAV_CHOSEN);
        p.rect_filled(Rect::from_min_size(r.min, Vec2::new(5.0, r.height())), 0.0, ACCENT);
    } else if resp.hovered() {
        p.rect_filled(r, 0.0, NAV_HOVER);
    }
    let color = if chosen { Color32::WHITE } else { Color32::from_rgb(200, 203, 208) };
    p.text(Pos2::new(r.left() + 24.0, r.center().y), egui::Align2::LEFT_CENTER, label,
        egui::FontId::proportional(21.0), color);
    rects.insert(name.to_owned(), r);
    resp.clicked()
}

/// The navigation list. Before a session: Connect to a Mac (a new Mac, typed by hand), Your Macs (the saved ones),
/// App settings. During a session: the settings tabs. Quit is at the bottom, like SteamVR's Power.
fn draw_nav(ui: &mut egui::Ui, s: &MenuState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    ui.add_space(18.0);
    ui.horizontal(|ui| {
        ui.add_space(24.0);
        ui.label(RichText::new("ScreenPane").strong().size(24.0));
    });
    ui.add_space(14.0);
    match &s.connect {
        Some(c) => {
            let new_mac = st.page == Page::Edit && c.profile.is_none();
            if nav_item(ui, rects, "New Mac", "Connect to a Mac", new_mac) && !new_mac {
                actions.push(Action::NewProfile);
                st.page = Page::Edit;
                st.edit_tab = EditTab::Mac;
            }
            let macs = matches!(st.page, Page::Macs | Page::Login) || (st.page == Page::Edit && !new_mac);
            if nav_item(ui, rects, "Macs", "Your Macs", macs) {
                st.page = Page::Macs;
            }
            if nav_item(ui, rects, "App settings", "App settings", st.page == Page::App) {
                st.page = Page::App;
            }
        }
        None => {
            for (t, name, label) in [(SettingsTab::Screens, "Screens", "Screens"), (SettingsTab::Mac, "Mac", "Macs"),
                (SettingsTab::Mic, "Mic", "Microphone"), (SettingsTab::App, "App", "App settings")] {
                if nav_item(ui, rects, &format!("tab {name}"), label, st.tab == t) {
                    st.tab = t;
                }
            }
        }
    }
    // Quit at the bottom of the list.
    let bottom = Rect::from_min_max(Pos2::new(0.0, ui.max_rect().bottom() - 68.0), ui.max_rect().max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(bottom), |ui| {
        ui.painter().hline(bottom.x_range(), bottom.top(), Stroke::new(1.0, Color32::from_rgb(60, 63, 69)));
        ui.add_space(9.0);
        if nav_item(ui, rects, "Quit", "Quit ScreenPane", false) {
            actions.push(Action::Quit);
        }
    });
}

/// A button whose rect is kept (for tests) under `name`. True when clicked.
fn button(ui: &mut egui::Ui, rects: &mut Rects, name: &str, label: &str, selected: bool, size: Option<[f32; 2]>) -> bool {
    // An outline at rest (`Button::selectable` has no frame when not chosen); the chosen one is filled blue.
    let b = egui::Button::new(label).selected(selected);
    let r = match size {
        Some(s) => ui.add_sized(s, b),
        None => ui.add(b),
    };
    rects.insert(name.to_owned(), r.rect);
    r.clicked()
}

/// The main action of a page: filled with the accent colour. True when clicked (and enabled).
fn primary(ui: &mut egui::Ui, rects: &mut Rects, name: &str, label: &str, enabled: bool, size: [f32; 2]) -> bool {
    let b = egui::Button::new(RichText::new(label).strong().color(Color32::WHITE)).fill(ACCENT_DARK)
        .stroke(Stroke::NONE);
    let r = ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, b)).inner;
    rects.insert(name.to_owned(), r.rect);
    r.clicked()
}

/// A line of help: small and grey.
fn help(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(HELP));
}

/// A page title, with an optional line under it.
fn title(ui: &mut egui::Ui, text: &str, sub: Option<&str>) {
    ui.heading(RichText::new(text).strong());
    if let Some(s) = sub {
        ui.label(RichText::new(s).color(HELP));
    }
}

/// The last error, in a red box.
fn error_box(ui: &mut egui::Ui, error: &Option<String>) {
    if let Some(e) = error {
        egui::Frame::new().fill(Color32::from_rgb(70, 30, 30)).corner_radius(8).inner_margin(8.0).show(ui, |ui| {
            ui.colored_label(ERROR, e);
        });
    }
}

/// A row of tabs.
fn tabs<T: Copy + PartialEq>(ui: &mut egui::Ui, rects: &mut Rects, current: &mut T, names: &[(T, &str)]) {
    ui.horizontal(|ui| {
        for &(t, name) in names {
            if button(ui, rects, &format!("tab {name}"), name, *current == t, Some([150.0, 40.0])) {
                *current = t;
            }
        }
    });
    ui.separator();
}

/// "label: [a] [b]" with help under it: two choices, true for the first. Some(new value) when changed.
fn choice(ui: &mut egui::Ui, rects: &mut Rects, label: &str, names: [&str; 2], value: bool, help_text: &str)
    -> Option<bool> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.add_sized([200.0, 34.0], egui::Label::new(label));
        for (name, v) in names.iter().zip([true, false]) {
            if button(ui, rects, &format!("{label}: {name}"), name, value == v, Some([170.0, 34.0])) && value != v {
                out = Some(v);
            }
        }
    });
    if !help_text.is_empty() {
        ui.add_space(-6.0);
        ui.horizontal(|ui| {
            ui.add_space(210.0);
            help(ui, help_text);
        });
    }
    out
}

/// "label  [less] value [more]": a value changed in steps.
#[allow(clippy::too_many_arguments)]
fn stepper(ui: &mut egui::Ui, rects: &mut Rects, label: &str, value: &str, less: (&str, &str), more: (&str, &str))
    -> (bool, bool) {
    let mut out = (false, false);
    ui.horizontal(|ui| {
        ui.add_sized([200.0, 36.0], egui::Label::new(label));
        out.0 = button(ui, rects, less.0, less.1, false, Some([130.0, 38.0]));
        ui.add_sized([110.0, 36.0], egui::Label::new(RichText::new(value).strong()));
        out.1 = button(ui, rects, more.0, more.1, false, Some([130.0, 38.0]));
    });
    out
}

/// The second screen's angle: Around me (the arc), Flatter, Turn in.
fn side_angle(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, angle: Option<f32>, arc: f32) {
    ui.horizontal(|ui| {
        ui.add_sized([200.0, 36.0], egui::Label::new("Second screen"));
        let now = angle.unwrap_or(arc);
        if button(ui, rects, "Angle auto", "Around me", angle.is_none(), Some([130.0, 38.0])) && angle.is_some() {
            actions.push(Action::SideAngle(None));
        }
        if button(ui, rects, "Angle less", "Flatter", false, Some([110.0, 38.0])) {
            actions.push(Action::SideAngle(Some(((now / SIDE_STEP_DEG).round() - 1.0).max(0.0) * SIDE_STEP_DEG)));
        }
        ui.add_sized([60.0, 36.0], egui::Label::new(RichText::new(format!("{now:.0}\u{b0}")).strong()));
        if button(ui, rects, "Angle more", "Turn in", false, Some([110.0, 38.0])) {
            actions.push(Action::SideAngle(Some((((now / SIDE_STEP_DEG).round() + 1.0) * SIDE_STEP_DEG)
                .min(MAX_SIDE_ANGLE_DEG))));
        }
    });
    ui.add_space(-6.0);
    ui.horizontal(|ui| {
        ui.add_space(210.0);
        help(ui, "Around me: both screens face you on a curve. Flatter / Turn in: the first screen stays in \
            front, the second turns toward you.");
    });
}

/// The Mac's resolution, for one screen. The Mac does not resize two virtual displays.
fn resolution_choice(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, now: Resolution, dual: bool,
    make: fn(Resolution) -> Action) {
    ui.horizontal(|ui| {
        ui.add_sized([200.0, 34.0], egui::Label::new("Resolution"));
        if dual {
            help(ui, "Two screens: change it in the Mac's Displays settings.");
            return;
        }
        for r in Resolution::ALL {
            if button(ui, rects, &format!("Resolution: {r}"), &r.to_string(), r == now, Some([120.0, 34.0])) && r != now {
                actions.push(make(r));
            }
        }
    });
    if !dual {
        ui.add_space(-6.0);
        ui.horizontal(|ui| {
            ui.add_space(210.0);
            help(ui, "A higher number shows more of the Mac. 2560x1440 has softer text.");
        });
    }
}

/// The curve of the screens: Flat, Slight, Around me.
fn curve_choice(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, curve: f32) {
    ui.horizontal(|ui| {
        ui.add_sized([200.0, 36.0], egui::Label::new("Curve"));
        for (name, value) in [("Flat", 0.0), ("Slight", 0.5), ("Around me", 1.0)] {
            // The choice nearest to the saved value is the chosen one.
            let chosen = [0.0f32, 0.5, 1.0].iter().all(|o| (value - curve).abs() <= (o - curve).abs());
            if button(ui, rects, &format!("Curve: {name}"), name, chosen, Some([130.0, 36.0])) && !chosen {
                actions.push(Action::Curve(value));
            }
        }
    });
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

/// A bar at the bottom of the page: buttons from the left. (Quit is in the navigation list.)
fn bottom_bar(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, left: impl FnOnce(&mut egui::Ui,
    &mut Rects, &mut Vec<Action>)) {
    // The bar is a strip fixed at the bottom of the page; its buttons grow from the left.
    // (The ui's own max_rect grows when a widget is too wide, so the page rect is kept in the context.)
    let page = ui.ctx().data(|d| d.get_temp::<Rect>(egui::Id::new("page_rect"))).unwrap_or(ui.max_rect());
    let strip = Rect::from_min_max(Pos2::new(page.left(), page.bottom() - 42.0), page.max);
    // Where the page's content ends (for the tests: it must not run into the bar).
    rects.insert("content end".into(), Rect::from_min_size(Pos2::new(page.left(), ui.min_rect().bottom()), egui::Vec2::ZERO));
    rects.insert("bar".into(), strip);
    ui.painter().hline(page.x_range(), strip.top() - 5.0, ui.visuals().widgets.noninteractive.bg_stroke);
    ui.scope_builder(egui::UiBuilder::new().max_rect(strip).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| left(ui, rects, actions));
}

// ---- During a session ----

fn draw_session(ui: &mut egui::Ui, s: &MenuState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    let name = match st.tab {
        SettingsTab::Screens => "Screens",
        SettingsTab::Mac => "Macs",
        SettingsTab::Mic => "Microphone",
        SettingsTab::App => "App settings",
    };
    title(ui, name, Some(&s.status));
    ui.add_space(6.0);
    draw_tab(ui, s, st, actions, rects);
    bottom_bar(ui, rects, actions, |ui, rects, actions| {
        let all = if s.macs.len() >= 2 { "Disconnect all" } else { "Disconnect" };
        if button(ui, rects, "Disconnect", all, false, Some([120.0, 40.0])) {
            actions.push(Action::Disconnect);
        }
        let stats = if s.stats_panel { "Hide stats" } else { "Show stats" };
        if button(ui, rects, "Stats", stats, s.stats_panel, Some([120.0, 40.0])) {
            actions.push(Action::StatsPanel(!s.stats_panel));
        }
        if button(ui, rects, "Keyboard", "Keyboard", s.keyboard_panel, Some([120.0, 40.0])) {
            actions.push(Action::MacKeyboard(!s.keyboard_panel));
        }
        if button(ui, rects, "Close menu", "Close menu", false, Some([120.0, 40.0])) {
            actions.push(Action::Close);
        }
    });
}

/// The body of the chosen tab.
fn draw_tab(ui: &mut egui::Ui, s: &MenuState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    match st.tab {
        SettingsTab::Screens => draw_screens(ui, s, actions, rects),
        SettingsTab::Mac => {
            draw_macs_list(ui, s, actions, rects);
        }
        SettingsTab::Mic => draw_mic(ui, &s.mic, st, actions, rects),
        SettingsTab::App => draw_app(ui, s, st, actions, rects),
    }
}

/// The warning of a Mac (its display is too big), if any. Its place is in `rects` as "Mac warning N" (for tests).
fn mac_warning(ui: &mut egui::Ui, rects: &mut Rects, i: usize, mac: &MacLine) {
    if let Some(w) = &mac.warning {
        let r = ui.label(RichText::new(w).small().color(ERROR));
        rects.insert(format!("Mac warning {}", i + 1), r.rect);
    }
}

/// Mac tab: a row per Mac when there are two (with its own Disconnect), and Add a Mac.
fn draw_macs_list(ui: &mut egui::Ui, s: &MenuState, actions: &mut Vec<Action>, rects: &mut Rects) {
    if s.macs.len() >= 2 {
        ui.add_space(8.0);
        for (i, mac) in s.macs.iter().enumerate() {
            egui::Frame::new().fill(CARD).corner_radius(10).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("Mac {}: {}", i + 1, mac.name)).strong());
                        help(ui, &mac.state);
                        mac_warning(ui, rects, i, mac);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if button(ui, rects, &format!("Disconnect Mac {}", i + 1), "Disconnect", false,
                            Some([150.0, 40.0])) {
                            actions.push(Action::DisconnectMac(i));
                        }
                    });
                });
            });
        }
    }
    if s.macs.len() == 1 {
        mac_warning(ui, rects, 0, &s.macs[0]);
    }
    ui.add_space(8.0);
    if primary(ui, rects, "Add a Mac", "Add a Mac", s.can_add_mac, [200.0, 40.0]) {
        actions.push(Action::AddMac);
    }
    if !s.can_add_mac && s.macs.len() >= 2 {
        help(ui, "Two Macs is the most.");
    }
}

/// Screens tab: how many, the Mac's resolution, size and place.
fn draw_screens(ui: &mut egui::Ui, s: &MenuState, actions: &mut Vec<Action>, rects: &mut Rects) {
    if let Some(v) = choice(ui, rects, "Screens", ["One", "Two"], !s.dual,
        "Two: the Mac gets two displays, side by side here.") {
        actions.push(Action::Dual(!v));
    }
    if s.dual {
        side_angle(ui, rects, actions, s.side_angle_deg, s.arc_angle_deg);
    }
    resolution_choice(ui, rects, actions, s.resolution, s.dual, Action::Resolution);
    let mut slider = |ui: &mut egui::Ui, name: &str, value: f32, range: (f32, f32), steps: Option<[&str; 2]>,
        make: fn(f32) -> Action| {
        ui.horizontal(|ui| {
            ui.add_sized([200.0, 36.0], egui::Label::new(name));
            let mut v = value;
            let r = ui.add(egui::Slider::new(&mut v, range.0..=range.1).suffix(" m").fixed_decimals(2));
            rects.insert(name.to_owned(), r.rect);
            // The slider also "changes" a value when it rounds it to 2 decimals for display: not the user.
            if r.changed() && (v - value).abs() > 0.0051 {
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
    curve_choice(ui, rects, actions, s.curve);
    ui.horizontal(|ui| {
        ui.add_sized([200.0, 36.0], egui::Label::new(""));
        if button(ui, rects, "Recentre", "Put in front of me", false, Some([240.0, 40.0])) {
            actions.push(Action::Recentre);
        }
    });
    help(ui, "Tip: point at a screen and hold the grip to move it; with the grip held, the stick changes its \
        distance and size.");
}

/// App settings (also a page before a session): view, input, debug.
fn draw_app(ui: &mut egui::Ui, s: &MenuState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    ui.horizontal(|ui| {
        for (t, name) in [(AppTab::View, "View"), (AppTab::Input, "Input"), (AppTab::Debug, "Debug")] {
            if button(ui, rects, &format!("app {name}"), name, st.app_tab == t, Some([120.0, 36.0])) {
                st.app_tab = t;
            }
        }
    });
    ui.add_space(4.0);
    match st.app_tab {
        AppTab::View => {
            let c = s.cursor_scale;
            let (less, more) = stepper(ui, rects, "Mac pointer size", &format!("x{c:.2}"),
                ("Pointer smaller", "Smaller"), ("Pointer bigger", "Bigger"));
            if less {
                actions.push(Action::CursorScale((c / 1.25).clamp(CURSOR_SCALE.0, CURSOR_SCALE.1)));
            }
            if more {
                actions.push(Action::CursorScale((c * 1.25).clamp(CURSOR_SCALE.0, CURSOR_SCALE.1)));
            }
            if let Some(v) = choice(ui, rects, "Stats panel", ["On", "Off"], s.stats_panel,
                "Charts about the stream: speed, lost packets, CPU. Yellow is above a warning line.") {
                actions.push(Action::StatsPanel(v));
            }
        }
        AppTab::Input => {
            if let Some(v) = choice(ui, rects, "Scrolling", ["Normal", "Reversed"], !s.scroll_reverse,
                "With the stick and a mouse wheel.") {
                actions.push(Action::ScrollReverse(!v));
            }
            let v = s.scroll_speed;
            let (less, more) = stepper(ui, rects, "Scroll speed", &format!("x{v:.2}"),
                ("Scroll slower", "Slower"), ("Scroll faster", "Faster"));
            if less {
                actions.push(Action::ScrollSpeed((v / 1.5).clamp(SCROLL_SPEED.0, SCROLL_SPEED.1)));
            }
            if more {
                actions.push(Action::ScrollSpeed((v * 1.5).clamp(SCROLL_SPEED.0, SCROLL_SPEED.1)));
            }
            ui.label("Keyboard layout");
            help(ui, "For a keyboard connected to the Frame. Choose the layout printed on its keys.");
            layout_grid(ui, rects, s, actions);
        }
        AppTab::Debug => {
            if let Some(v) = choice(ui, rects, "Log", ["Detailed", "Normal"], s.debug_log,
                "Detailed: what each tile did every second, and the Wi-Fi link, in ~/.local/state/screenpane.") {
                actions.push(Action::DebugLog(v));
            }
            if let Some(v) = choice(ui, rects, "After a lost packet", ["Smear", "Freeze"], s.smear_after_loss,
                "Freeze: a strip stops until the Mac sends a full picture. Smear: it keeps moving, damaged.") {
                actions.push(Action::SmearAfterLoss(v));
            }
            if let Some(v) = choice(ui, rects, "Picture copy", ["Whole canvas", "Changed tiles"],
                s.full_canvas_copy, "Whole canvas uses more GPU. Try it only if parts flicker with old pictures.") {
                actions.push(Action::FullCanvasCopy(v));
            }
            if let Some(v) = choice(ui, rects, "Measurements", ["On", "Off"], s.measure,
                "Frame times, power and Wi-Fi each second, in the log and a file. Uses a little CPU.") {
                actions.push(Action::Measure(v));
            }
            if let Some(v) = choice(ui, rects, "Mac frame rate", ["30", "60"], s.mac_fps_30,
                "30 uses less battery on the Frame and the Mac. A change connects to the Macs again.") {
                actions.push(Action::MacFps30(v));
            }
        }
    }
}

// ---- Before a session ----

fn draw_before_session(ui: &mut egui::Ui, s: &MenuState, c: &ConnectState, st: &mut UiState,
    actions: &mut Vec<Action>, rects: &mut Rects) {
    // A failed connection (wrong password, Mac gone) is shown on the login page, where it can be fixed.
    if c.error.is_some() && st.page == Page::Macs && c.profile.is_some() {
        st.page = Page::Login;
    }
    match st.page {
        Page::Macs => draw_macs(ui, c, st, actions, rects),
        Page::Login => draw_login(ui, c, st, actions, rects),
        Page::Edit => draw_edit(ui, s, c, st, actions, rects),
        Page::App => {
            title(ui, "App settings", Some("These are the same for every Mac."));
            ui.add_space(6.0);
            draw_app(ui, s, st, actions, rects);
            bottom_bar(ui, rects, actions, |_, _, _| {});
        }
    }
}

/// The Macs page: a card per saved profile, the Mac on the USB cable, and a new profile.
fn draw_macs(ui: &mut egui::Ui, c: &ConnectState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    if c.adding {
        title(ui, "Add a Mac", Some("Choose a Mac to add to this session."));
    } else {
        title(ui, "Your Macs", Some("Choose a Mac to connect to."));
    }
    error_box(ui, &if c.profile.is_none() { c.error.clone() } else { None });
    ui.add_space(4.0);
    let cable_known = c.usb_mac.as_ref().is_some_and(|ip| c.profiles.iter().any(|p| &p.host == ip));
    if let Some(ip) = c.usb_mac.as_ref().filter(|_| !cable_known) {
        egui::Frame::new().fill(Color32::from_rgb(26, 52, 40)).corner_radius(10).inner_margin(12.0)
            .stroke(Stroke::new(1.5, Color32::from_rgb(90, 200, 130))).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("A Mac is on the USB cable").strong());
                        help(ui, &format!("{ip}: the best connection, no lost pictures."));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary(ui, rects, "Use USB", "Set it up", true, [150.0, 42.0]) {
                            actions.push(Action::NewCableProfile);
                            st.page = Page::Edit;
                            st.edit_tab = EditTab::Mac;
                        }
                    });
                });
            });
    }
    if c.profiles.is_empty() {
        ui.add_space(12.0);
        ui.label(RichText::new("No Macs yet").strong());
        help(ui, "1. On the Mac: System Settings > General > Sharing > Screen Sharing: on.");
        help(ui, "2. Here: Connect to a Mac, then type its name or address and your account.");
        help(ui, "3. Connect, and type your password. You can save it with a PIN.");
    }
    let card_w = (ui.max_rect().width() - 10.0) / 2.0;
    for pair in c.profiles.iter().take(MAX_CARDS).enumerate().collect::<Vec<_>>().chunks(2) {
        ui.horizontal(|ui| {
            for &(i, p) in pair {
                egui::Frame::new().fill(CARD).corner_radius(10).inner_margin(12.0).show(ui, |ui| {
                    ui.set_width(card_w - 24.0);
                    ui.vertical(|ui| {
                        let name = if p.name.is_empty() { &p.host } else { &p.name };
                        ui.label(RichText::new(name).strong().size(22.0));
                        help(ui, &format!("{} @ {}", p.user, p.host));
                        let mut tags = p.summary.clone();
                        if c.usb_mac.as_deref() == Some(p.host.as_str()) {
                            tags = format!("On the USB cable. {tags}");
                        }
                        help(ui, &tags);
                        ui.horizontal(|ui| {
                            let go = if p.saved_password { "Connect (PIN)" } else { "Connect" };
                            if primary(ui, rects, &format!("open {i}"), go, true, [180.0, 40.0]) {
                                actions.push(Action::OpenProfile(i));
                                st.page = Page::Login;
                                st.pin_letters = false;
                            }
                            if button(ui, rects, &format!("edit {i}"), "Edit", false, Some([90.0, 40.0])) {
                                actions.push(Action::EditProfile(i));
                                st.page = Page::Edit;
                                st.edit_tab = EditTab::Mac;
                            }
                        });
                    });
                });
            }
        });
    }
    if c.profiles.len() > MAX_CARDS {
        help(ui, &format!("{} more: the most recently used are shown.", c.profiles.len() - MAX_CARDS));
    }
    bottom_bar(ui, rects, actions, |ui, rects, actions| {
        if c.adding && button(ui, rects, "Cancel", "Cancel", false, Some([120.0, 40.0])) {
            actions.push(Action::CancelAdd);
        }
    });
}

/// The login page of a profile: the password (or the PIN of a saved one), then Connect.
fn draw_login(ui: &mut egui::Ui, c: &ConnectState, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects) {
    ui.horizontal(|ui| {
        if button(ui, rects, "Back", "Back", false, Some([110.0, 40.0])) {
            st.page = Page::Macs;
        }
        let name = if c.name.is_empty() { c.host.as_str() } else { c.name.as_str() };
        ui.heading(RichText::new(name).strong());
        ui.label(RichText::new(format!("{} @ {}", c.user, c.host)).color(HELP));
        if c.adding {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, rects, "Cancel", "Cancel", false, Some([110.0, 40.0])) {
                    actions.push(Action::CancelAdd);
                }
            });
        }
    });
    if c.adding {
        help(ui, "Add a Mac to this session.");
    }
    error_box(ui, &c.error);
    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
    let pin_field = |ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>| {
        let dots = if c.pin_len == 0 { String::new() } else { "\u{25cf} ".repeat(c.pin_len) };
        field(ui, rects, actions, Field::Pin, "PIN", &dots, c.focus == Field::Pin);
    };
    if c.saved_password {
        ui.label("Your password is saved. Type your PIN to connect.");
        pin_field(ui, rects, actions);
    } else {
        let shown = c.password_shown.as_ref().map(|p| p.0.clone()).unwrap_or_else(|| "\u{25cf}".repeat(c.password_len));
        ui.horizontal(|ui| {
            field_inline(ui, rects, actions, Field::Password, "Password", &shown, c.focus == Field::Password, 470.0);
            let showing = c.password_shown.is_some();
            if button(ui, rects, "Show password", if showing { "Hide" } else { "Show" }, showing, Some([90.0, 38.0])) {
                actions.push(Action::ShowPassword(!showing));
            }
        });
        ui.horizontal(|ui| {
            ui.add_sized([130.0, 34.0], egui::Label::new("Save it"));
            for (name, v) in [("With a PIN", true), ("No", false)] {
                if button(ui, rects, name, name, c.options.save_password == v, Some([140.0, 36.0]))
                    && c.options.save_password != v {
                    actions.push(Action::Option(Opt::SavePassword, v));
                }
            }
        });
        if c.options.save_password {
            pin_field(ui, rects, actions);
            help(ui, "Next time, the PIN alone connects. Use 6 or more digits; the password is encrypted with it.");
        }
    }
    ui.add_space(4.0);
    let connect = if c.busy { "Connecting\u{2026}" } else { "Connect" };
    let pressed = if c.focus == Field::Pin && !st.pin_letters {
        keypad(ui, st, actions, rects, ("Connect", connect, !c.busy))
    } else {
        // Next goes between the password and the PIN, when there is a PIN to type with it.
        let next = (!c.saved_password && c.options.save_password)
            .then_some(if c.focus == Field::Password { Field::Pin } else { Field::Password });
        keyboard(ui, st, actions, rects, next, ("Connect", connect, !c.busy))
    };
    if pressed {
        actions.push(Action::Connect);
    }
}

/// The profile editor: the Mac and account, and the options kept with the profile.
fn draw_edit(ui: &mut egui::Ui, s: &MenuState, c: &ConnectState, st: &mut UiState, actions: &mut Vec<Action>,
    rects: &mut Rects) {
    ui.horizontal(|ui| {
        // A new Mac is a page of the navigation list; a saved one is opened from Your Macs, so it has Back.
        if c.profile.is_some() && button(ui, rects, "Back", "Back", false, Some([110.0, 40.0])) {
            st.page = Page::Macs;
        }
        ui.heading(RichText::new(if c.profile.is_some() { "Edit Mac" } else { "Connect to a Mac" }).strong());
    });
    tabs(ui, rects, &mut st.edit_tab, &[(EditTab::Mac, "Mac"), (EditTab::Options, "Options")]);
    match st.edit_tab {
        EditTab::Mac => {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            field(ui, rects, actions, Field::Name, "Name", &c.name, c.focus == Field::Name);
            field(ui, rects, actions, Field::Host, "Address", &c.host, c.focus == Field::Host);
            field(ui, rects, actions, Field::User, "Account", &c.user, c.focus == Field::User);
            help(ui, match c.focus {
                Field::Name => "Any name you like, for example \"Studio Mac\".",
                Field::Host => "The Mac's name (like mymac.local) or IP address. Sharing settings on the Mac show it.",
                _ => "Your account name on the Mac (the short name, as in your home folder).",
            });
            let next = match c.focus {
                Field::Name => Field::Host,
                Field::Host => Field::User,
                _ => Field::Name,
            };
            if keyboard(ui, st, actions, rects, Some(next), ("Options", "Options >", true)) {
                st.edit_tab = EditTab::Options;
            }
        }
        EditTab::Options => {
            let o = c.options;
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
            // choice() gives true for the first name; `flip` when the first name means the option is off.
            #[allow(clippy::too_many_arguments)]
            fn opt(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, label: &str, names: [&str; 2],
                on: bool, flip: bool, which: Opt, h: &str) {
                if let Some(v) = choice(ui, rects, label, names, on != flip, h) {
                    actions.push(Action::Option(which, v != flip));
                }
            }
            opt(ui, rects, actions, "Session", ["Share screen", "Log in as me"], o.separate, true, Opt::Separate,
                "Share: the screen of whoever is logged in at the Mac. Log in as me: your own session.");
            opt(ui, rects, actions, "Screens", ["One", "Two"], o.dual, true, Opt::Dual, "Two: the Mac gets two displays.");
            if o.dual {
                side_angle(ui, rects, actions, o.side_angle_deg, s.arc_angle_deg);
            }
            resolution_choice(ui, rects, actions, o.resolution, o.dual, Action::ResolutionOption);
            opt(ui, rects, actions, "Sound", ["On", "Off"], o.audio, false, Opt::Audio, "The Mac's sound plays in the headset.");
            opt(ui, rects, actions, "Microphone", ["On", "Off"], o.mic, false, Opt::Mic,
                "Your voice goes to the Mac. Needs the Remote Mic app on the Mac.");
        }
    }
    bottom_bar(ui, rects, actions, |ui, rects, actions| {
        let ok = !c.host.trim().is_empty() && !c.user.trim().is_empty();
        if primary(ui, rects, "Save", "Save", ok, [140.0, 40.0]) {
            actions.push(Action::SaveProfile);
            st.page = Page::Macs;
        }
        if let Some(i) = c.profile
            && button(ui, rects, "Delete", "Delete", false, Some([120.0, 40.0]))
        {
            actions.push(Action::DeleteProfile(i));
            st.page = Page::Macs;
        }
        if !ok {
            help(ui, "Type the address and account first.");
        }
    });
}

/// A text field: a label and a button that shows the text (with a cursor when chosen) and takes the focus.
fn field(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, f: Field, label: &str, text: &str,
    focused: bool) {
    ui.horizontal(|ui| field_inline(ui, rects, actions, f, label, text, focused, 580.0));
}

#[allow(clippy::too_many_arguments)]
fn field_inline(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, f: Field, label: &str, text: &str,
    focused: bool, width: f32) {
    ui.add_sized([130.0, 34.0], egui::Label::new(label));
    let shown = if focused { format!("{text}\u{2502}") } else { text.to_owned() };
    // A dark box with an outline; blue while it has the focus.
    let b = egui::Button::new(RichText::new(shown).monospace().size(20.0)).fill(Color32::from_rgb(18, 19, 21))
        .stroke(if focused { Stroke::new(2.0, ACCENT) } else { Stroke::new(1.5, OUTLINE) });
    let r = ui.add_sized([width, 38.0], b);
    rects.insert(label.to_owned(), r.rect);
    if r.clicked() {
        actions.push(Action::Focus(f));
    }
}

/// The number pad for a PIN: big keys, Delete, and the page's action; "abc" for a PIN with letters.
fn keypad(ui: &mut egui::Ui, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects,
    last: (&str, &str, bool)) -> bool {
    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
    let key = [150.0, 56.0];
    let left = ((ui.available_width() - 3.0 * key[0] - 2.0 * 8.0) / 2.0).max(0.0);
    for row in ["123", "456", "789"] {
        ui.horizontal(|ui| {
            ui.add_space(left);
            for ch in row.chars() {
                let label = RichText::new(ch.to_string()).size(28.0).strong();
                let r = ui.add_sized(key, egui::Button::new(label));
                rects.insert(format!("key {ch}"), r.rect);
                if r.clicked() {
                    actions.push(Action::Key(TextKey::Char(ch)));
                }
            }
        });
    }
    ui.horizontal(|ui| {
        ui.add_space(left);
        if button(ui, rects, "abc", "abc", false, Some(key)) {
            st.pin_letters = true;
        }
        let r = ui.add_sized(key, egui::Button::new(RichText::new("0").size(28.0).strong()));
        rects.insert("key 0".into(), r.rect);
        if r.clicked() {
            actions.push(Action::Key(TextKey::Char('0')));
        }
        if button(ui, rects, "\u{232b}", "Delete", false, Some(key)) {
            actions.push(Action::Key(TextKey::Backspace));
        }
    });
    let (name, label, enabled) = last;
    ui.horizontal(|ui| {
        ui.add_space(left);
        primary(ui, rects, name, label, enabled, [3.0 * key[0] + 16.0, 48.0])
    }).inner
}

/// The on-screen keyboard. `next`: the field the Next key goes to (None: no Next key). The last button: name for
/// tests, label, enabled, what it does.
fn keyboard(ui: &mut egui::Ui, st: &mut UiState, actions: &mut Vec<Action>, rects: &mut Rects, next: Option<Field>,
    last: (&str, &str, bool)) -> bool {
    let rows: [&str; 4] = if st.symbols {
        ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~\u{20ac}\u{a3}\u{a7}"]
    } else {
        ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm.-"]
    };
    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
    for row in rows {
        ui.horizontal(|ui| {
            for ch in row.chars() {
                let ch = if st.shift { ch.to_uppercase().next().unwrap_or(ch) } else { ch };
                let r = ui.add_sized([68.0, 44.0], egui::Button::new(RichText::new(ch.to_string()).size(22.0)));
                rects.insert(format!("key {ch}"), r.rect);
                if r.clicked() {
                    actions.push(Action::Key(TextKey::Char(ch)));
                    st.shift = false;
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if button(ui, rects, "Shift", "Shift", st.shift, Some([100.0, 44.0])) {
            st.shift = !st.shift;
        }
        let sym = if st.symbols { "abc" } else { "#+=" };
        if button(ui, rects, sym, sym, false, Some([70.0, 44.0])) {
            st.symbols = !st.symbols;
        }
        if st.pin_letters && button(ui, rects, "123", "123", false, Some([70.0, 44.0])) {
            st.pin_letters = false;
        }
        if button(ui, rects, "space", "space", false, Some([150.0, 44.0])) {
            actions.push(Action::Key(TextKey::Char(' ')));
        }
        if button(ui, rects, "\u{232b}", "Delete", false, Some([70.0, 44.0])) {
            actions.push(Action::Key(TextKey::Backspace));
        }
        if let Some(f) = next
            && button(ui, rects, "Next", "Next", false, Some([80.0, 44.0]))
        {
            actions.push(Action::Focus(f));
        }
        let (name, label, enabled) = last;
        primary(ui, rects, name, label, enabled, [150.0, 44.0])
    }).inner
}

/// A text field of the Mic tab: a button that shows the text and takes the focus, and maybe a button after it.
#[allow(clippy::too_many_arguments)]
fn mic_field(ui: &mut egui::Ui, rects: &mut Rects, actions: &mut Vec<Action>, field: MicField, label: &str,
    text: &str, focused: bool, after: Option<(&str, Action)>) {
    ui.horizontal(|ui| {
        ui.add_sized([120.0, 34.0], egui::Label::new(label));
        let shown = if focused { format!("{text}\u{2502}") } else { text.to_owned() };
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
    if let Some(v) = choice(ui, rects, "Microphone to the Mac", ["On", "Off"], m.enabled,
        "Your voice goes to the Mac, as a microphone there.") {
        actions.push(Action::Mic(v));
    }
    // With the keyboard shown there is no room for the status line, and the panel says what to do.
    if !matches!(m.panel, MicPanel::Code { .. } | MicPanel::Locked { .. }) {
        ui.label(&m.status);
    }
    error_box(ui, &m.error);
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
            help(ui, "Needs the Remote Mic app, running on the Mac. Pairing is done once.");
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
            help(ui, "Type the code the Mac shows. A PIN saves the pairing; without one it is forgotten when \
                ScreenPane closes. Use 6 or more characters.");
            mic_field(ui, rects, actions, MicField::Code, "Code", code, *focus == MicField::Code,
                Some(("Cancel pairing", Action::MicCancel)));
            let dots = "\u{25cf}".repeat(*pin_len);
            mic_field(ui, rects, actions, MicField::Pin, "PIN", &dots, *focus == MicField::Pin, None);
            if keyboard(ui, st, actions, rects, None, ("Confirm", "Confirm", true)) {
                actions.push(Action::MicConfirm);
            }
        }
        MicPanel::Locked { pin_len } => {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            let dots = "\u{25cf}".repeat(*pin_len);
            ui.label("Type the PIN to use the saved pairing.");
            mic_field(ui, rects, actions, MicField::Pin, "PIN", &dots, true,
                Some(("Forget pairing", Action::MicForget)));
            let unlock = if st.pin_letters {
                keyboard(ui, st, actions, rects, None, ("Unlock", "Unlock", true))
            } else {
                keypad(ui, st, actions, rects, ("Unlock", "Unlock", true))
            };
            if unlock {
                actions.push(Action::MicUnlock);
            }
        }
        MicPanel::Paired => {
            help(ui, "The microphone is recorded only while this is On, you are connected, and the Mac answers.");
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
    const SIZE: (u32, u32) = (1560, 1326);

    fn state() -> MenuState {
        MenuState { status: "test".into(), dual: false,
            resolution: Resolution::P1080, width_m: 1.8, distance_m: 1.5, height_m: 0.0, side_angle_deg: None,
            arc_angle_deg: 62.5, curve: 0.0, cursor_scale: 2.0,
            scroll_speed: 1.0, scroll_reverse: false, stats_panel: false, debug_log: false, full_canvas_copy: false,
            smear_after_loss: false, measure: false, mac_fps_30: false,
            layouts: LAYOUTS.to_vec(), layout: Some(0), connect: None, mic: MicState::default(),
            macs: Vec::new(), can_add_mac: false, keyboard_panel: false }
    }

    fn options() -> ConnectOptions {
        ConnectOptions { separate: false, dual: false, resolution: Resolution::P1080, audio: true,
            mic: false, side_angle_deg: None, save_password: true }
    }

    fn card(name: &str, host: &str, saved: bool) -> ProfileCard {
        ProfileCard { name: name.into(), host: host.into(), user: "me".into(), summary: "One screen".into(),
            saved_password: saved }
    }

    fn connect_state() -> MenuState {
        MenuState { connect: Some(ConnectState { name: "Studio".into(), host: "mac.local".into(), user: "me".into(),
            password_len: 3, password_shown: None, pin_len: 0, saved_password: false, focus: Field::Password,
            error: None, busy: false, profiles: vec![card("Studio", "mac.local", false), card("", "mini.local", true)],
            profile: Some(0), options: options(), usb_mac: None, adding: false }), ..state() }
    }

    fn with(s: &MenuState, f: impl FnOnce(&mut ConnectState)) -> MenuState {
        let mut s = s.clone();
        f(s.connect.as_mut().unwrap());
        s
    }

    fn run(m: &mut Menu, s: &MenuState, at: Option<(f32, f32)>, pressed: bool) -> Vec<Action> {
        let (a, out) = m.frame(s, at, pressed, 0.016);
        out.discard();
        a
    }

    /// Clicks the widget `name`: aim, press, release, then one more frame so the menu shows the result. Returns
    /// the actions.
    fn click(m: &mut Menu, s: &MenuState, name: &str) -> Vec<Action> {
        let r = *m.rects.get(name).unwrap_or_else(|| panic!("no widget {name:?} in {:?}", {
            let mut k: Vec<_> = m.rects.keys().collect();
            k.sort();
            k
        }));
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
            assert!(r.max.x <= size.x + 0.5 && r.max.y <= size.y + 0.5, "{name} fits in the menu: {r:?}");
        }
        if let (Some(end), Some(bar)) = (m.rects.get("content end"), m.rects.get("bar")) {
            assert!(end.max.y <= bar.min.y - 5.0, "the page ends at {} and runs into the bottom bar at {}", end.max.y,
                bar.min.y);
        }
    }

    #[test]
    fn screens_tab_buttons_give_actions() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        let (a, out) = m.frame(&s, None, false, 0.016);
        assert!(a.is_empty());
        assert!(!out.primitives.is_empty(), "the menu draws something");
        assert!(!out.textures_delta.set.is_empty(), "the font texture comes with the first frame");
        out.discard();
        fits(&m);
        assert_eq!(click(&mut m, &s, "Screens: Two"), vec![Action::Dual(true)]);
        assert_eq!(click(&mut m, &s, "Screens: One"), vec![], "already chosen: no action");
        assert_eq!(click(&mut m, &s, "Bigger"), vec![Action::Width(1.8 * STEP)]);
        assert_eq!(click(&mut m, &s, "Closer"), vec![Action::Distance(1.5 / STEP)]);
        assert_eq!(click(&mut m, &s, "Recentre"), vec![Action::Recentre]);
        assert_eq!(click(&mut m, &s, "Curve: Slight"), vec![Action::Curve(0.5)]);
        assert_eq!(click(&mut m, &s, "Curve: Around me"), vec![Action::Curve(1.0)]);
        assert_eq!(click(&mut m, &s, "Curve: Flat"), vec![], "already chosen: no action");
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
        assert_eq!(click(&mut m, &s, "Close menu"), vec![Action::Close]);
        assert_eq!(click(&mut m, &s, "Quit"), vec![Action::Quit]);
    }

    #[test]
    fn mac_and_app_tabs() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        click(&mut m, &s, "tab Mac");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Disconnect"), vec![Action::Disconnect]);
        click(&mut m, &s, "tab App");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Pointer bigger"), vec![Action::CursorScale(2.5)]);
        assert_eq!(click(&mut m, &s, "Stats panel: On"), vec![Action::StatsPanel(true)]);
        click(&mut m, &s, "app Input");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Scrolling: Reversed"), vec![Action::ScrollReverse(true)]);
        assert_eq!(click(&mut m, &s, "Scroll faster"), vec![Action::ScrollSpeed(1.5)]);
        assert_eq!(click(&mut m, &s, "Portugal (Mac)"), vec![Action::Layout(3)]);
        assert_eq!(click(&mut m, &s, "US"), vec![], "already in use");
        click(&mut m, &s, "app Debug");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Log: Detailed"), vec![Action::DebugLog(true)]);
        assert_eq!(click(&mut m, &s, "Picture copy: Whole canvas"), vec![Action::FullCanvasCopy(true)]);
        assert_eq!(click(&mut m, &s, "After a lost packet: Smear"), vec![Action::SmearAfterLoss(true)]);
        assert_eq!(click(&mut m, &s, "Measurements: On"), vec![Action::Measure(true)]);
        assert_eq!(click(&mut m, &s, "Mac frame rate: 30"), vec![Action::MacFps30(true)]);
        assert_eq!(click(&mut m, &s, "After a lost packet: Freeze"), vec![], "already in use");
    }

    #[test]
    fn keyboard_button_shows_and_hides_the_keyboard_panel() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Keyboard"), vec![Action::MacKeyboard(true)]);
        let k = MenuState { keyboard_panel: true, ..state() };
        run(&mut m, &k, None, false);
        assert_eq!(click(&mut m, &k, "Keyboard"), vec![Action::MacKeyboard(false)]);
        // The menu body never shows keys, and the tabs work as before.
        assert_eq!(click(&mut m, &k, "tab Mic"), vec![]);
        assert!(m.rects.contains_key("Close menu"));
        assert!(!m.rects.contains_key("space") && !m.rects.contains_key("Return"), "no keyboard in the menu");
    }

    fn two_macs() -> MenuState {
        MenuState { macs: vec![
            MacLine { name: "Studio".into(), state: "connected".into(), warning: None },
            MacLine { name: "A very long Mac name for the second one".into(), state: "reconnecting".into(),
                warning: None }],
            ..state() }
    }

    #[test]
    fn two_macs_have_a_row_each() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = two_macs();
        run(&mut m, &s, None, false);
        click(&mut m, &s, "tab Mac");
        fits(&m);
        assert!(m.rects.contains_key("Disconnect Mac 1"));
        assert_eq!(click(&mut m, &s, "Disconnect Mac 2"), vec![Action::DisconnectMac(1)]);
        assert_eq!(click(&mut m, &s, "Disconnect Mac 1"), vec![Action::DisconnectMac(0)]);
        assert_eq!(click(&mut m, &s, "Disconnect"), vec![Action::Disconnect], "Disconnect all");
        assert_eq!(click(&mut m, &s, "Add a Mac"), vec![], "two Macs is the most");
        // One Mac: no rows.
        let one = MenuState { macs: vec![MacLine { name: "Studio".into(), state: "connected".into(), warning: None }],
            ..state() };
        run(&mut m, &one, None, false);
        assert!(!m.rects.contains_key("Disconnect Mac 1"));
    }

    const TOO_BIG: &str = "5120x2880 is too big for the Frame. Choose 3840x2160 or less in the Mac's Displays \
        settings.";

    #[test]
    fn too_big_warning_shows_with_one_mac_and_with_two() {
        let mut m = Menu::new(SIZE, 1.5);
        let line = |warning: Option<&str>| MacLine { name: "Studio".into(), state: "connected".into(),
            warning: warning.map(str::to_owned) };
        let one = MenuState { macs: vec![line(Some(TOO_BIG))], ..state() };
        run(&mut m, &one, None, false);
        click(&mut m, &one, "tab Mac");
        fits(&m);
        assert!(m.rects.contains_key("Mac warning 1"), "one Mac: the Mac tab shows the warning");
        let fine = MenuState { macs: vec![line(None)], ..state() };
        run(&mut m, &fine, None, false);
        assert!(!m.rects.contains_key("Mac warning 1"), "no warning, no line");
        let mut two = two_macs();
        two.macs[1].warning = Some(TOO_BIG.into());
        run(&mut m, &two, None, false);
        fits(&m);
        assert!(!m.rects.contains_key("Mac warning 1") && m.rects.contains_key("Mac warning 2"));
        assert!(m.rects["Mac warning 2"].max.x <= m.size_points().x, "the long text wraps inside the menu");
    }

    #[test]
    fn add_a_mac_button() {
        let mut m = Menu::new(SIZE, 1.5);
        let mut s = state();
        run(&mut m, &s, None, false);
        click(&mut m, &s, "tab Mac");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Add a Mac"), vec![], "not allowed");
        s.can_add_mac = true;
        run(&mut m, &s, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Add a Mac"), vec![Action::AddMac]);
    }

    #[test]
    fn adding_pages_cancel() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = with(&connect_state(), |c| c.adding = true);
        run(&mut m, &s, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Cancel"), vec![Action::CancelAdd]);
        assert_eq!(click(&mut m, &s, "open 0"), vec![Action::OpenProfile(0)]);
        fits(&m);
        assert!(m.rects.contains_key("Password"), "the login page");
        assert_eq!(click(&mut m, &s, "Cancel"), vec![Action::CancelAdd]);
        // Not adding: no Cancel.
        let plain = connect_state();
        click(&mut m, &plain, "Back");
        run(&mut m, &plain, None, false);
        assert!(!m.rects.contains_key("Cancel"));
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
        assert_eq!(click(&mut m, &unpaired, "Microphone to the Mac: On"), vec![Action::Mic(true)]);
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
        assert_eq!(click(&mut m, &locked, "key 7"), vec![Action::Key(TextKey::Char('7'))], "a number pad");
        assert_eq!(click(&mut m, &locked, "Unlock"), vec![Action::MicUnlock]);
        assert_eq!(click(&mut m, &locked, "Forget pairing"), vec![Action::MicForget]);
        let paired = with(MicPanel::Paired, true);
        run(&mut m, &paired, None, false);
        assert_eq!(click(&mut m, &paired, "Microphone to the Mac: Off"), vec![Action::Mic(false)]);
        assert_eq!(click(&mut m, &paired, "Pair again"), vec![Action::MicPair]);
    }

    #[test]
    fn resolution_list() {
        for r in Resolution::ALL {
            let ((w, h), s) = (r.points(), r.scale());
            assert!(w * s <= 3840 && h * s <= 2160, "{r}");
            assert_eq!(r.to_string().parse(), Ok(r));
        }
        assert_eq!((Resolution::P1080.scale(), Resolution::P1440.scale()), (2, 1));
        assert!("dynamic".parse::<Resolution>().is_err(), "the old setting");
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        assert_eq!(click(&mut m, &s, "Resolution: 2560x1440"), vec![Action::Resolution(Resolution::P1440)]);
        assert_eq!(click(&mut m, &s, "Resolution: 1920x1080"), vec![], "already chosen");
        fits(&m);
        let mut m = Menu::new(SIZE, 1.5);
        run(&mut m, &MenuState { dual: true, ..state() }, None, false);
        assert!(!m.rects.contains_key("Resolution: 2560x1440"), "two screens: changed on the Mac");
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
        let a = run(&mut m, &s, at(r.right() - 60.0), true);
        let width = a.iter().find_map(|a| if let Action::Width(w) = a { Some(*w) } else { None });
        assert!(width.is_some_and(|w| w > 1.8), "{a:?}");
    }

    #[test]
    fn macs_page_lists_profiles_and_opens_one() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = connect_state();
        run(&mut m, &s, None, false);
        fits(&m);
        assert!(m.rects.contains_key("open 1") && m.rects.contains_key("edit 0"));
        assert!(!m.rects.contains_key("Use USB"), "no cable");
        assert_eq!(click(&mut m, &s, "open 0"), vec![Action::OpenProfile(0)]);
        assert!(m.rects.contains_key("Password"), "the login page");
        click(&mut m, &s, "Back");
        assert_eq!(click(&mut m, &s, "edit 1"), vec![Action::EditProfile(1)]);
        assert!(m.rects.contains_key("Address"), "the editor");
        click(&mut m, &s, "Back");
        assert_eq!(click(&mut m, &s, "New Mac"), vec![Action::NewProfile], "Connect to a Mac");
        // The app answers NewProfile with an empty profile.
        let new = with(&s, |c| c.profile = None);
        run(&mut m, &new, None, false);
        assert!(!m.rects.contains_key("Back"), "a page of the navigation list: no Back");
        assert_eq!(click(&mut m, &new, "New Mac"), vec![], "already there: the typed fields stay");
        click(&mut m, &new, "Macs");
        click(&mut m, &s, "App settings");
        fits(&m);
        assert!(!m.rects.contains_key("open 0"));
        click(&mut m, &s, "Macs");
        assert!(m.rects.contains_key("open 0"));
        assert_eq!(click(&mut m, &s, "Quit"), vec![Action::Quit]);
        // Many profiles: six cards, and they still fit.
        let many = with(&s, |c| c.profiles = (0..9).map(|i| card(&format!("Mac {i}"), "h", false)).collect());
        run(&mut m, &many, None, false);
        fits(&m);
        assert!(m.rects.contains_key("open 5") && !m.rects.contains_key("open 6"));
        // No profiles: the steps to start.
        let none = with(&s, |c| c.profiles.clear());
        run(&mut m, &none, None, false);
        fits(&m);
    }

    #[test]
    fn macs_page_offers_the_mac_on_the_usb_cable() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = with(&connect_state(), |c| c.usb_mac = Some("10.86.200.234".into()));
        run(&mut m, &s, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Use USB"), vec![Action::NewCableProfile]);
        assert!(m.rects.contains_key("Address"), "the editor, to name it and type the account");
        // A profile for the cable already: no offer.
        let known = with(&s, |c| c.profiles.push(card("Cable", "10.86.200.234", false)));
        click(&mut m, &known, "Macs");
        assert!(!m.rects.contains_key("Use USB"));
    }

    #[test]
    fn login_page_types_the_password_and_connects() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = connect_state();
        run(&mut m, &s, None, false);
        click(&mut m, &s, "open 0");
        fits(&m);
        assert_eq!(click(&mut m, &s, "key q"), vec![Action::Key(TextKey::Char('q'))]);
        assert_eq!(click(&mut m, &s, "Shift"), vec![]);
        assert_eq!(click(&mut m, &s, "key Q"), vec![Action::Key(TextKey::Char('Q'))], "Shift: upper case");
        assert_eq!(click(&mut m, &s, "key w"), vec![Action::Key(TextKey::Char('w'))], "Shift was for one key");
        assert_eq!(click(&mut m, &s, "#+="), vec![]);
        assert_eq!(click(&mut m, &s, "key @"), vec![Action::Key(TextKey::Char('@'))]);
        click(&mut m, &s, "abc");
        assert_eq!(click(&mut m, &s, "\u{232b}"), vec![Action::Key(TextKey::Backspace)]);
        assert_eq!(click(&mut m, &s, "Show password"), vec![Action::ShowPassword(true)]);
        assert_eq!(click(&mut m, &s, "Next"), vec![Action::Focus(Field::Pin)], "save password on: a PIN next");
        assert_eq!(click(&mut m, &s, "No"), vec![Action::Option(Opt::SavePassword, false)]);
        assert_eq!(click(&mut m, &s, "Connect"), vec![Action::Connect]);
        // The PIN: a number pad, with letters if wanted.
        let pin = with(&s, |c| c.focus = Field::Pin);
        run(&mut m, &pin, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &pin, "key 5"), vec![Action::Key(TextKey::Char('5'))]);
        assert_eq!(click(&mut m, &pin, "Connect"), vec![Action::Connect]);
        click(&mut m, &pin, "abc");
        assert!(m.rects.contains_key("key q"), "letters for the PIN");
        click(&mut m, &pin, "123");
        assert!(!m.rects.contains_key("key q"), "back to the number pad");
        // A wrong password: the error on the login page.
        let failed = with(&s, |c| c.error = Some("wrong password".into()));
        click(&mut m, &failed, "Back");
        run(&mut m, &failed, None, false);
        assert!(m.rects.contains_key("Password"), "back on the login page to fix it");
    }

    #[test]
    fn login_with_a_saved_password_asks_only_the_pin() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = with(&connect_state(), |c| {
            c.saved_password = true;
            c.focus = Field::Pin;
        });
        run(&mut m, &s, None, false);
        click(&mut m, &s, "open 1");
        fits(&m);
        assert!(!m.rects.contains_key("Password"));
        assert_eq!(click(&mut m, &s, "key 1"), vec![Action::Key(TextKey::Char('1'))]);
        let busy = with(&s, |c| c.busy = true);
        run(&mut m, &busy, None, false);
        assert_eq!(click(&mut m, &busy, "Connect"), vec![], "connecting: not again");
    }

    #[test]
    fn editor_types_the_mac_and_sets_options() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = with(&connect_state(), |c| c.focus = Field::Name);
        run(&mut m, &s, None, false);
        click(&mut m, &s, "edit 0");
        fits(&m);
        assert_eq!(click(&mut m, &s, "Address"), vec![Action::Focus(Field::Host)]);
        assert_eq!(click(&mut m, &s, "key m"), vec![Action::Key(TextKey::Char('m'))]);
        assert_eq!(click(&mut m, &s, "Next"), vec![Action::Focus(Field::Host)], "from Name to Address");
        assert_eq!(click(&mut m, &s, "Options"), vec![]);
        fits(&m);
        assert_eq!(click(&mut m, &s, "Session: Log in as me"), vec![Action::Option(Opt::Separate, true)]);
        assert_eq!(click(&mut m, &s, "Screens: Two"), vec![Action::Option(Opt::Dual, true)]);
        assert_eq!(click(&mut m, &s, "Resolution: 2560x1440"), vec![Action::ResolutionOption(Resolution::P1440)]);
        assert_eq!(click(&mut m, &s, "Sound: Off"), vec![Action::Option(Opt::Audio, false)]);
        assert_eq!(click(&mut m, &s, "Microphone: On"), vec![Action::Option(Opt::Mic, true)]);
        let two = with(&s, |c| c.options.dual = true);
        run(&mut m, &two, None, false);
        fits(&m);
        assert_eq!(click(&mut m, &two, "Angle more"), vec![Action::SideAngle(Some(70.0))]);
        assert_eq!(click(&mut m, &two, "Delete"), vec![Action::DeleteProfile(0)]);
        click(&mut m, &two, "edit 0");
        assert_eq!(click(&mut m, &two, "Save"), vec![Action::SaveProfile]);
        assert!(m.rects.contains_key("open 0"), "saved: back to the Macs");
        // A new profile: no Delete, and Save needs the address and the account.
        let empty = with(&s, |c| {
            c.profile = None;
            c.host.clear();
        });
        click(&mut m, &empty, "New Mac");
        assert!(!m.rects.contains_key("Delete"));
        assert_eq!(click(&mut m, &empty, "Save"), vec![]);
    }

    #[test]
    fn the_move_bar_is_held_while_the_trigger_is() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        run(&mut m, &s, None, false);
        let r = m.rects["move bar"];
        let size = m.size_points();
        assert!(r.min.y >= size.y - MOVE_STRIP - 0.5 && r.max.y <= size.y + 0.5, "under the panel: {r:?}");
        let at = |p: Pos2| Some((p.x / size.x, p.y / size.y));
        run(&mut m, &s, at(r.center()), false);
        assert!(!m.moving(), "aimed at, not pressed");
        assert!(run(&mut m, &s, at(r.center()), true).is_empty());
        assert!(m.moving());
        // The panel moves with the ray: the pointer may leave the bar, the press stays with it.
        run(&mut m, &s, at(Pos2::new(r.center().x, 300.0)), true);
        assert!(m.moving());
        assert!(run(&mut m, &s, at(Pos2::new(r.center().x, 300.0)), false).is_empty(), "no click on the page");
        assert!(!m.moving());
        // A press on the page is no move.
        let screens = m.rects["Screens: Two"];
        run(&mut m, &s, at(screens.center()), true);
        assert!(!m.moving());
    }

    #[test]
    fn the_pointer_is_drawn_on_the_menu() {
        let mut m = Menu::new(SIZE, 1.5);
        let s = state();
        let count = |m: &mut Menu, at| {
            let (_, out) = m.frame(&s, at, false, 0.016);
            let n: usize = out.primitives.iter().map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                _ => 0,
            }).sum();
            out.discard();
            n
        };
        count(&mut m, None);
        let without = count(&mut m, None);
        let with_pointer = count(&mut m, Some((0.01, 0.99)));
        assert!(with_pointer > without, "{with_pointer} vertices with the pointer, {without} without");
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
