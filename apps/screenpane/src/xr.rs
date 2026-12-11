// SPDX-License-Identifier: AGPL-3.0-or-later
//! `screenpane xr` (milestone M1): the Mac screen on a quad in XR.
//!
//! Sources: a live Mac (pippin session), or `--clip-dir` with one Annex B file per tile (`band0.hevc` ...), which
//! runs without a Mac or a password (for unattended tests). Every second it logs: XR frames, frames the runtime
//! wanted, frames drawn, pictures per tile, and (clips) decode times per tile.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossbeam_channel::Receiver;
use pippin_core::reconnect::{OnEnd, Reconnector};
use pippin_core::session::{self, CursorShape, Event, Session};
use pippin_core::video::decoder::{Layout, Picture};
use screenpane_decode::{ClipOptions, ClipPlayer, DecodeTimes, FRAME_FAST_CPUS, TileStore, pin_current_thread};
use screenpane_render::{Column, CanvasLayout, Converter, PlaneData};
use screenpane_hid::{Hid, HidEvent, HidOptions, KeyboardLayout};
use pippin_core::proto::messages::DisplayRequest;
use screenpane_input::{Layout as Arrangement, Mouse, Mover, Pointer, PointerConfig, PointerEvent, Screen, Surface,
    Vec3, rotate_y};
use screenpane_render::menu::MenuRenderer;
use screenpane_hid::keymap::{LAYOUTS, layout_index};
use screenpane_ui::keyboard::KeyboardView;
use screenpane_ui::stats::StatsView;
use screenpane_ui::{
    Action, ConnectOptions, ConnectState, Field, MacLine, Menu, MenuState, Opt, ProfileCard, Resolution, TextKey,
};

use crate::macs;
use crate::mic::Mic;
use crate::netstats::{Cpu, History, Rates, Sample, StatsFile, WifiWatch, parse_line, udp_rcvbuf_errors};
use crate::settings::{MAX_SERVERS, Server, Settings};
use crate::vault::{MIN_PIN, Vault};
use zeroize::Zeroizing;
use screenpane_openvr::{CursorDraw, FrameInput, Status, UiPanel, Xr};
use tracing::{debug, info, warn};

#[derive(clap::Args)]
pub struct XrArgs {
    /// Play test clips from this folder (band0.hevc, band1.hevc, ...) instead of connecting to a Mac.
    #[arg(long, conflicts_with_all = ["host", "user", "second_host"])]
    pub clip_dir: Option<PathBuf>,
    /// A second set of test clips, side by side with `--clip-dir` (a test of two Macs without Macs; ADR 0011).
    /// Not saved in the settings file.
    #[arg(long, requires = "clip_dir")]
    pub clip_dir2: Option<PathBuf>,
    /// A second Mac at the same time (host name or IPv4 address; ADR 0011). Both passwords are typed on the
    /// terminal, so it needs `--password-prompt terminal` (or the host and `--user` with a terminal). The two
    /// Macs need two IP addresses. Not saved in the settings file.
    #[arg(long)]
    pub second_host: Option<String>,
    /// macOS account on the second Mac. Default: --user.
    #[arg(long, requires = "second_host")]
    pub second_user: Option<String>,
    /// Frame rate for clips.
    #[arg(long, default_value_t = 60.0)]
    pub clip_fps: f64,
    /// Host name or IPv4 address of the Mac (not with --clip-dir).
    pub host: Option<String>,
    /// macOS account name.
    #[arg(short, long)]
    pub user: Option<String>,
    #[arg(long, default_value_t = 5900)]
    pub port: u16,
    /// Size of the Mac's virtual display in points: 1280x720, 1440x900, 1920x1080 or 2560x1440 (one pixel per
    /// point, the others two). Not with `--layout dual`: each display is 1920x1080 (change it on the Mac).
    #[arg(long, default_value_t = Resolution::P1080)]
    pub resolution: Resolution,
    /// single: one screen. dual: two Mac displays (Apple's "two virtual displays", High Performance: one video
    /// stream each, 3840x2160 each), shown as two screens side by side.
    #[arg(long, value_enum, default_value_t = LayoutKind::Single)]
    pub layout: LayoutKind,
    #[arg(long, default_value_t = 4)]
    pub decode_threads: u32,
    #[command(flatten)]
    pub session: crate::SessionArgs,
    /// Stop after this many seconds; 0 runs until the session ends or Ctrl-C.
    #[arg(long, default_value_t = 0)]
    pub seconds: u64,
    /// Width of one screen in metres. In XR: hold the grip on a screen to move it; with the grip held, the stick
    /// moves it away or closer (up/down) and resizes it (left/right); a stick click recentres it.
    #[arg(long, default_value_t = 1.8)]
    pub width_m: f32,
    /// Screen distance in metres.
    #[arg(long, default_value_t = 1.5)]
    pub distance_m: f32,
    /// Width of each screen in metres with two screens (`--layout dual`).
    #[arg(long, default_value_t = 1.25)]
    pub dual_width_m: f32,
    /// Screen distance in metres with two screens.
    #[arg(long, default_value_t = 1.0)]
    pub dual_distance_m: f32,
    /// Screen centre height relative to the start position, in metres.
    #[arg(long, default_value_t = 0.0)]
    pub height_m: f32,
    /// Keyboards and mice paired with or plugged into the Frame. auto: use every one found (they are grabbed:
    /// Ctrl+Alt+Super+Escape gives them back to SteamOS and takes them again). off: none.
    #[arg(long, value_enum, default_value_t = Devices::Auto)]
    pub keyboard: Devices,
    /// xkb layout of the keyboard, for example `us`, `pt`, `de` (empty: xkb's default, `us`).
    #[arg(long, default_value = "")]
    pub keyboard_layout: String,
    /// xkb layout variant, for example `mac` (Apple keyboards).
    #[arg(long, default_value = "")]
    pub keyboard_variant: String,
    /// xkb keyboard model (empty: `pc105`).
    #[arg(long, default_value = "")]
    pub keyboard_model: String,
    /// xkb options, for example `ctrl:nocaps`.
    #[arg(long)]
    pub keyboard_options: Option<String>,
    /// Size of the Mac's pointer: 1 = its shapes' own pixels on the canvas; the menu changes it.
    #[arg(long, default_value_t = 2.0)]
    pub cursor_scale: f32,
    /// How much the screens curve: 0 (flat) to 1 (a circle around the user). Only with the `steamvr` feature; the
    /// menu changes it.
    #[arg(long, default_value_t = 0.0)]
    pub curve: f32,
    /// Wheel clicks per second with the controller stick fully tilted (curved: half a tilt is a quarter).
    #[arg(long, default_value_t = 60.0)]
    pub scroll_speed: f32,
    /// Wheel clicks sent to the Mac per mouse wheel notch (one click scrolls very little on macOS).
    #[arg(long, default_value_t = 3)]
    pub wheel_clicks: u32,
    /// Reverse the scroll direction (stick and mouse wheel), for example against macOS natural scrolling.
    #[arg(long)]
    pub reverse_scroll: bool,
    /// Canvas pixels per mouse count with 2 pixels per Mac point (2 = one point per count); half with 1.
    #[arg(long, default_value_t = 2.0)]
    pub mouse_speed: f32,
    /// Saved settings file (default `~/.config/screenpane/settings.conf`). Options you do not type come from it;
    /// it is written when the app ends. It never holds the password.
    #[arg(long)]
    pub settings: Option<PathBuf>,
    /// Do not read or write the settings file.
    #[arg(long)]
    pub no_settings: bool,
    /// Show the stats panel (network, decoding, CPU, audio graphs) next to the screens; the menu turns it on and off.
    #[arg(long)]
    pub stats_panel: bool,
    /// Show the keyboard panel (keys typed into the Mac) below the screens; the menu's Keyboard button and the
    /// panel's own hide key turn it on and off.
    #[arg(long)]
    pub keyboard_panel: bool,
    /// Use the SteamVR keyboard in place of our own panel. While it is open SteamVR takes the controllers, so the
    /// screens cannot be used, and it has no cmd, control or option keys. Not saved.
    #[arg(long)]
    pub steamvr_keyboard: bool,
    /// Start with the menu open (the left controller's menu button opens and closes it).
    #[arg(long)]
    pub menu_open: bool,
    /// Debug: convert and submit even when the runtime shows nothing (headset not worn).
    #[arg(long)]
    pub always_draw: bool,
    /// Debug: convert and copy the whole canvas for every update (the old way), not only the tiles that changed.
    /// To compare GPU time, or if the screens flicker with old pictures (a runtime that does not keep swapchain
    /// images; unverified for SteamVR until tested).
    #[arg(long)]
    pub full_canvas_copy: bool,
    /// Two screens: the second one's angle to the first, degrees (None: on an arc around the user). Menu only.
    #[arg(skip)]
    pub side_angle_deg: Option<f32>,
    /// After a lost packet, keep decoding the damaged pictures (pippin `AfterLoss::Conceal`). Menu only.
    #[arg(skip)]
    pub smear_after_loss: bool,
    /// Measure each second: frame times (with the render thread's CPU time), power, the Wi-Fi link. Written to
    /// the log (`xr frames` line) and to `stats-<pid>-frame.jsonl` next to the Macs' metrics. Also in the menu.
    #[arg(long)]
    pub measure: bool,
    /// Let the decode threads use every CPU (by default the last CPU of the set is kept for the render loop).
    #[arg(long)]
    pub decode_on_all_cores: bool,
    /// Ask the Macs for 30 pictures a second, not 60 (less decode work and less power). Also in the menu.
    #[arg(long)]
    pub mac_fps_30: bool,
    /// Debug: write every access unit the decoders get (Annex B, with an index next to it) to this file, and
    /// display 2's to `<name>-display2.<ext>`, for replaying a glitch offline. Private screen content: keep it on
    /// the Frame or in `tests/`, never in git.
    #[arg(long)]
    pub dump_hevc: Option<PathBuf>,
    /// Debug: after `--snapshot-after` seconds, save the converted picture as a PPM image here.
    #[arg(long)]
    pub snapshot: Option<PathBuf>,
    #[arg(long, default_value_t = 5)]
    pub snapshot_after: u64,
    /// Where to type the password. terminal: on the terminal. xr: on the Connect page in the headset (for the
    /// launcher in the Frame's library). auto: the terminal if there is one and the host and account are known.
    #[arg(long, value_enum, default_value_t = PasswordPrompt::Auto)]
    pub password_prompt: PasswordPrompt,
    /// Reconnect by itself when the connection drops (pippin's policy: waits 1 s, then up to 30 s between tries;
    /// gives up after 10 minutes without a picture). The password stays in memory only.
    #[arg(long, value_enum, default_value_t = crate::Toggle::On)]
    pub reconnect: crate::Toggle,
    /// Append pippin's per-second metrics (JSON lines) to this file (live only). The second Mac's go to the same
    /// name with `-2` before the extension.
    #[arg(long)]
    pub stats_json: Option<PathBuf>,
}

/// Size of the menu image (pixels) and panel width (metres).
/// Keep in step with the tests in `screenpane-ui` (SIZE): they check that every widget fits.
/// Wider than tall since 2026-12-11: a navigation list on the left, as in SteamVR (same pixels per metre as before).
/// The last 66 pixels (`screenpane_ui::MOVE_STRIP` at 1.5 pixels per point) are the strip with the move bar.
const MENU_PX: (u32, u32) = (1560, 1326);
const MENU_WIDTH_M: f32 = 0.78;

/// The menu panel: in front of the user, below the middle of the screens, facing them.
fn menu_panel(a: &Arrangement) -> Screen {
    let d = (a.distance_m - 0.3).clamp(0.45, 0.8);
    let c = rotate_y(Vec3 { x: 0.0, y: 0.0, z: -d }, a.yaw);
    Screen { center: Vec3 { x: c.x, y: a.height_m - 0.3, z: c.z }, yaw: a.yaw, pitch: 0.0, width_m: MENU_WIDTH_M,
        height_m: MENU_WIDTH_M * MENU_PX.1 as f32 / MENU_PX.0 as f32, u_range: (0.0, 1.0), v_range: (0.0, 1.0),
        curve_radius_m: None }
}

/// The menu while its move bar is held: the point `uv` of the panel (where the ray took it) is on the ray at `dist`
/// metres from the hand, and the panel turns to face `head` (sideways only; upright like the default place).
fn dragged_menu(template: &Screen, ray: &screenpane_input::Ray, head: Vec3, dist: f32, uv: (f32, f32)) -> Screen {
    let d = ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
    let p = Vec3 { x: ray.position.x + d.x * dist, y: ray.position.y + d.y * dist, z: ray.position.z + d.z * dist };
    // `rotate_y` turns -Z to (-sin, 0, -cos): this yaw puts the panel on the far side of the line from the head.
    let yaw = (-(p.x - head.x)).atan2(-(p.z - head.z));
    let at_zero = Screen { center: Vec3::default(), yaw, pitch: 0.0, ..*template };
    let q = at_zero.point(uv, 0.0);
    Screen { center: Vec3 { x: p.x - q.x, y: p.y - q.y, z: p.z - q.z }, ..at_zero }
}

/// Size of the stats panel image (pixels) and its width (metres).
const STATS_PX: (u32, u32) = (1200, 1300);
const STATS_WIDTH_M: f32 = 0.8;

/// Where the stats panel starts: left of the leftmost screen with a gap, a little closer, facing the user. Then
/// it moves on its own (grip, like a screen).
fn stats_layout(a: &Arrangement) -> Arrangement {
    let edge = a.left_edge();
    let d = a.distance_m.min(1.4);
    let yaw = a.yaw + edge + 0.12 + (STATS_WIDTH_M / 2.0 / d).atan();
    Arrangement { yaw, height_m: a.height_m, distance_m: d, width_m: STATS_WIDTH_M, panels: 1, gap_m: 0.0,
        side_angle_deg: None, curve: 0.0 }
}

/// The stats panel where its layout puts it.
fn stats_panel(l: &Arrangement) -> Screen {
    l.surface(STATS_PX).panels[0]
}

/// Size of the keyboard panel image (pixels), its width (metres) and how far its top leans back (a keyboard on a
/// desk). A full-size keyboard: 20.4 key units wide (the main 15, Cut/Copy/Paste on the left, Home/End/the arrows on
/// the right), each key the size it had when the panel was the main keys only (1120 px, 0.6 m).
const KEYBOARD_PX: (u32, u32) = (1560, 540);
const KEYBOARD_WIDTH_M: f32 = 0.84;
const KEYBOARD_PITCH: f32 = 30.0 * std::f32::consts::PI / 180.0;

/// Where the keyboard panel starts: in front of the user, below the bottom edge of the screens (a hand's width
/// lower, at about desk height), a little closer than the screens. Then it moves on its own (grip, like a screen).
fn keyboard_layout(a: &Arrangement) -> Arrangement {
    let screen_h = a.width_m / a.panels.max(1) as f32 * 9.0 / 16.0;
    let panel_h = KEYBOARD_WIDTH_M * KEYBOARD_PX.1 as f32 / KEYBOARD_PX.0 as f32;
    let height = a.height_m - screen_h / 2.0 - 0.12 - panel_h / 2.0 * KEYBOARD_PITCH.cos();
    Arrangement { yaw: a.yaw, height_m: height.max(-0.8), distance_m: (a.distance_m - 0.4).clamp(0.4, 0.7),
        width_m: KEYBOARD_WIDTH_M, panels: 1, gap_m: 0.0, side_angle_deg: None,
        curve: 0.0 }
}

/// The keyboard panel where its layout puts it, leaned back.
fn keyboard_panel(l: &Arrangement) -> Screen {
    Screen { pitch: KEYBOARD_PITCH, ..l.surface(KEYBOARD_PX).panels[0] }
}

/// Which cursor to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorKind {
    /// Our dot (before the Mac sends a shape, and for clips).
    Dot,
    /// The Mac's shape with this id.
    Mac(u32),
    /// The Mac hid its pointer (a 0x0 shape).
    Hidden,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordPrompt {
    Auto,
    Terminal,
    Xr,
}

/// The Connect page's text, typed in XR. The password stays in memory only and is wiped after use.
struct ConnectForm {
    name: String,
    host: String,
    user: String,
    password: String,
    /// The PIN for a saved password (ADR 0008): wiped like the password.
    pin: String,
    focus: Field,
    error: Option<String>,
    busy: bool,
    options: ConnectOptions,
    /// The saved profile in the form (index into the saved Macs); None: a new one.
    profile: Option<usize>,
    /// "Show" is on: the password goes to the menu panel (memory only, never logged or saved).
    show_password: bool,
    /// The page was opened to add a Mac to the running session (ADR 0011).
    adding: bool,
}

impl ConnectForm {
    fn field(&mut self) -> &mut String {
        match self.focus {
            Field::Name => &mut self.name,
            Field::Host => &mut self.host,
            Field::User => &mut self.user,
            Field::Password => &mut self.password,
            Field::Pin => &mut self.pin,
        }
    }

    fn state(&self, servers: &[Server], saved: &[(String, String)], usb_mac: Option<std::net::Ipv4Addr>)
        -> ConnectState {
        let key = (self.host.trim().to_owned(), self.user.trim().to_owned());
        let profiles = servers.iter().map(|sv| ProfileCard { name: sv.name.clone(), host: sv.host.clone(),
            user: sv.user.clone(), summary: summary(sv),
            saved_password: saved.iter().any(|k| k.0 == sv.host && k.1 == sv.user) }).collect();
        ConnectState { name: self.name.clone(), host: self.host.clone(), user: self.user.clone(),
            password_len: self.password.chars().count(),
            password_shown: self.show_password.then(|| screenpane_ui::Shown(self.password.clone())),
            pin_len: self.pin.chars().count(), saved_password: saved.contains(&key), focus: self.focus,
            error: self.error.clone(), busy: self.busy, profiles, profile: self.profile, options: self.options,
            usb_mac: usb_mac.map(|a| a.to_string()), adding: self.adding }
    }

    /// Fills the form from a saved profile: no password, no PIN.
    fn load(&mut self, sv: &Server, profile: Option<usize>) {
        self.name = sv.name.clone();
        self.host = sv.host.clone();
        self.user = sv.user.clone();
        self.options = ConnectOptions { separate: sv.separate, dual: sv.dual,
            resolution: sv.resolution, audio: sv.audio, mic: sv.mic,
            side_angle_deg: sv.side_angle_deg, save_password: false };
        self.profile = profile;
        wipe(&mut self.password);
        wipe(&mut self.pin);
        self.show_password = false;
        self.error = None;
    }

    /// The profile this form describes.
    fn server(&self) -> Server {
        let o = self.options;
        Server { name: self.name.trim().to_owned(), host: self.host.trim().to_owned(),
            user: self.user.trim().to_owned(), separate: o.separate, dual: o.dual,
            resolution: o.resolution, audio: o.audio, mic: o.mic, side_angle_deg: o.side_angle_deg }
    }

    /// A Connect page for the Mac and options in `args`, with an optional reason (why we are back here).
    fn new(args: &XrArgs, dual: bool, resolution: Resolution, error: Option<String>) -> Self {
        ConnectForm {
            name: String::new(),
            profile: None,
            show_password: false,
            adding: false,
            host: args.host.clone().unwrap_or_default(),
            user: args.user.clone().unwrap_or_default(),
            password: String::new(),
            pin: String::new(),
            focus: if args.host.is_none() { Field::Host } else if args.user.is_none() { Field::User }
                else { Field::Password },
            error,
            busy: false,
            options: ConnectOptions {
                separate: args.session.kind == crate::SessionKind::Separate,
                dual,
                resolution,
                audio: args.session.audio == crate::Toggle::On,
                mic: false,
                side_angle_deg: args.side_angle_deg,
                save_password: false,
            },
        }
    }
}

/// Size and distance of the screens, kept apart for one screen and for two (two Mac displays are two monitors on
/// a desk, not one wall cut in half).
struct ScreenSizes {
    /// Width of one screen and distance, metres: one screen, two screens.
    single: (f32, f32),
    dual: (f32, f32),
}

impl ScreenSizes {
    /// Changes `a` to `panels` screens: keeps the size of the layout it leaves, takes the one of the new layout.
    fn switch(&mut self, a: &mut Arrangement, panels: u32) {
        self.keep(a);
        a.panels = panels.max(1);
        let (w, d) = if a.panels > 1 { self.dual } else { self.single };
        a.width_m = w * a.panels as f32;
        a.distance_m = d;
    }

    /// Remembers the size of the layout in use.
    fn keep(&mut self, a: &Arrangement) {
        let now = (a.width_m / a.panels.max(1) as f32, a.distance_m);
        if a.panels > 1 { self.dual = now } else { self.single = now }
    }
}

/// The answer of a vault thread: the opened password, or why not.
type Unlock = crossbeam_channel::Receiver<Result<Zeroizing<String>>>;

/// Wheel clicks per mouse wheel notch, with the menu's speed factor (at least 1).
fn wheel_clicks(base: u32, factor: f32) -> u32 {
    ((base as f32 * factor).round() as u32).max(1)
}

/// The size of each Mac display to ask for. Two displays per Mac: Apple's default (1920x1080 points at 2x). The Mac
/// does not resize two virtual displays; change their size on the Mac (System Settings > Displays).
fn wanted_display(displays: u32, r: Resolution) -> DisplayRequest {
    let r = if displays > 1 { Resolution::P1080 } else { r };
    let (width, height) = r.points();
    DisplayRequest { width, height, scale: r.scale() as f64 }
}

/// Asks every live Mac for `displays` displays of `req` each (see `ask_displays`). True if any took it.
fn ask_all(feeds: &mut [Feed], req: DisplayRequest, displays: u32) -> bool {
    let mut any = false;
    for live in feeds.iter_mut().filter_map(Feed::live_mut) {
        any |= ask_displays(live, req, displays);
    }
    any
}

/// Asks the live session for `displays` Mac displays of `req` each (side by side), now and after reconnects.
/// One display is resized in the session. The number of displays is asked for at login (two displays: one video
/// stream each), so a change from one to two or back starts a new session.
fn ask_displays(live: &mut Live, req: DisplayRequest, displays: u32) -> bool {
    let pixels = req.backing();
    info!("asking for {displays} display(s) of {}x{} points ({}x{} pixels)", req.width, req.height, pixels.0,
        pixels.1);
    let restart = displays != live.displays;
    live.request = req;
    live.displays = displays;
    if restart {
        live.restart();
        return true;
    }
    if displays > 1 {
        // Apple's viewer never resizes two virtual displays.
        return true;
    }
    let Some(s) = live.session.as_ref() else { return false };
    s.resize(req)
}

/// Overwrites a password before it is dropped.
fn wipe(s: &mut String) {
    // SAFETY: zero bytes are valid UTF-8.
    unsafe { s.as_mut_vec().fill(0) };
    s.clear();
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    Single,
    Dual,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Devices {
    Auto,
    Off,
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// Keeps the source alive while the loop runs.
enum Source {
    Clip(#[allow(dead_code)] ClipPlayer),
    Live(Box<Live>),
}

/// One picture source (one Mac, or one set of test clips) with its own tiles (ADR 0011). Tile numbers are local to
/// the feed; `macs::combine` gives the feed's place on the canvas. No feed = the Connect page.
struct Feed {
    source: Source,
    /// The new pictures of this feed, from its decoders.
    store: Arc<TileStore>,
    /// Pictures taken from `store`, not yet copied to the canvas. Index = the feed's own tile number.
    pending: Vec<Option<Picture>>,
    /// Tiles of a clip source (known from the number of files).
    expected_tiles: Option<u32>,
    /// The canvas columns of this feed (from its pictures); empty until the first picture.
    columns: Vec<Column>,
    /// This Mac's metrics files and the last minute of them. They go away with the feed.
    stats: FeedStats,
}

/// One Mac's metrics: the files its session writes (display 1 and display 2), and what was read from them.
#[derive(Default)]
struct FeedStats {
    /// Which metrics file the session has (1 = the plain name, n = `-n`), so that no two sessions share one.
    slot: Option<usize>,
    file: Option<StatsFile>,
    file2: Option<StatsFile>,
    history: History,
}

/// The metrics file of the Mac in `slot` (1 = `base`, n = `base-n`).
fn stats_path(base: &std::path::Path, slot: usize) -> PathBuf {
    if slot <= 1 { base.to_owned() } else { crate::nth_path(base, slot) }
}

/// The lowest slot no feed uses.
fn free_stats_slot(feeds: &[Feed]) -> usize {
    (1..).find(|n| !feeds.iter().any(|f| f.stats.slot == Some(*n))).unwrap_or(1)
}

impl Feed {
    fn new(source: Source, store: Arc<TileStore>, expected_tiles: Option<u32>) -> Self {
        Self { source, store, pending: Vec::new(), expected_tiles, columns: Vec::new(), stats: FeedStats::default() }
    }

    /// Reads the metrics file of `slot` under `base` (and display 2's). Lines already in it are old: skipped.
    fn with_stats(mut self, base: Option<&std::path::Path>, slot: usize) -> Self {
        if let Some(base) = base {
            let path = stats_path(base, slot);
            self.stats.file2 = Some(StatsFile::from_end(&display2_path(&path)));
            self.stats.file = Some(StatsFile::from_end(&path));
            self.stats.slot = Some(slot);
        }
        self
    }

    /// A feed for a live Mac, with a new tile store.
    fn live(live: Live) -> Self {
        Self::new(Source::Live(Box::new(live)), Arc::new(TileStore::default()), None)
    }

    /// The live session, while one is up.
    fn session(&self) -> Option<&Session> {
        match &self.source {
            Source::Live(l) => l.session.as_ref(),
            Source::Clip(_) => None,
        }
    }

    fn is_live(&self) -> bool {
        matches!(self.source, Source::Live(_))
    }

    fn live_ref(&self) -> Option<&Live> {
        match &self.source {
            Source::Live(l) => Some(l),
            Source::Clip(_) => None,
        }
    }

    fn live_mut(&mut self) -> Option<&mut Live> {
        match &mut self.source {
            Source::Live(l) => Some(l),
            Source::Clip(_) => None,
        }
    }
}

/// Sends a pointer event (canvas coordinates) to the Mac under it, with the Mac's own x and y. `last` is the Mac
/// of the last event: a change is logged. Nothing is sent without a canvas layout (`spans` empty).
fn send_pointer(feeds: &[Feed], router: &mut macs::Router, spans: &[macs::MacSpan], last: &mut Option<usize>,
    ev: &PointerEvent) {
    let Some((mac, x, y)) = router.route(spans, ev.buttons, ev.x, ev.y) else { return };
    if *last != Some(mac) {
        debug!("pointer to Mac {}", mac + 1);
        *last = Some(mac);
    }
    if let Some(session) = feeds.get(mac).and_then(Feed::session) {
        session.pointer(ev.buttons, x, y);
    }
}

/// Forget held buttons, held keys and cursor shapes (feeds were removed or no feed is left).
fn reset_routing(router: &mut macs::Router, held_keys: &mut macs::HeldKeys, cursor_shapes: &mut Vec<CursorKind>) {
    router.reset();
    held_keys.clear();
    cursor_shapes.clear();
}

/// The canvas columns of one feed, left to right: two Mac displays (one column of tiles each, each its own size,
/// from the Mac's answers), else one column from the first picture and the canvas size. None while the feed has
/// no picture.
fn feed_columns(feed: &Feed) -> Option<Vec<Column>> {
    let pending = &feed.pending;
    let first = pending.iter().flatten().next()?;
    let (width, tile_height) = (first.width, first.height);
    let displays: Vec<(u32, u32, u32)> = feed.session()
        .filter(|s| s.display_frames(1).is_some())
        .map(|s| (0..2).map_while(|i| s.display_canvas(i)).collect()).unwrap_or_default();
    let two = (displays.len() == 2 && displays.iter().all(|d| d.2 > 0)).then(|| {
        let mut first_tile = 0;
        let cols: Vec<Column> = displays.iter().map(|&(w, h, tiles)| {
            // The coded tile height: from a picture of this display, else Apple's (rows padded to 16).
            let th = pending[first_tile.min(pending.len())..(first_tile + tiles as usize).min(pending.len())]
                .iter().flatten().next().map_or(h.div_ceil(tiles).div_ceil(16) * 16, |p| p.height);
            first_tile += tiles as usize;
            Column { width: w, tile_height: th, tiles, height: h.min(th * tiles) }
        }).collect();
        cols
    }).filter(|cols| CanvasLayout::new(cols).is_some());
    Some(two.unwrap_or_else(|| {
        let (height, tiles) = match (feed.store.canvas(), feed.expected_tiles) {
            (Some((_, h)), _) => (h, h.div_ceil(tile_height)),
            (None, Some(n)) => (n * tile_height, n),
            (None, None) => (tile_height * 4, 4),
        };
        vec![Column { width, tile_height, tiles, height }]
    }))
}

/// A live Mac session that comes back by itself after a drop.
struct Live {
    /// Settings with the password (memory only), for reconnects.
    cfg: session::Config,
    /// The display size to ask for, and how many displays (also after a reconnect).
    request: DisplayRequest,
    displays: u32,
    session: Option<Session>,
    rx: Option<Receiver<Event>>,
    reconnector: Reconnector,
    retry_due: Option<Instant>,
    /// The Mac's address as typed (a name or an IPv4 address), for the menu and the saved settings.
    host: String,
    /// The link is up now (a Connected event, and no drop since).
    connected: bool,
    /// It was up at least once.
    was_connected: bool,
    /// Started from the Connect page and not connected yet: the page's profile and password are for this feed.
    from_form: bool,
    /// Keeps each display of the Mac within 4K (the Frame cannot decode more; ADR 0011).
    caps: [macs::ModeCap; 2],
}

/// What a live session reported this frame, for the main loop.
#[derive(Default)]
struct LiveNews {
    /// The session ended for good (with the reason).
    ended: Option<String>,
    cursors: Vec<CursorShape>,
    /// A new session started: input state on the Mac is gone.
    restarted: bool,
    /// The session reached Connected (the first time or after a reconnect).
    connected: bool,
}

impl Live {
    fn start(cfg: session::Config, request: DisplayRequest, displays: u32, reconnect: bool) -> Self {
        let (session, rx) = crate::start_session(cfg.clone(), request, displays);
        let host = cfg.host.to_string();
        Self { cfg, request, displays, session: Some(session), rx: Some(rx), reconnector: Reconnector::new(reconnect),
            retry_due: None, host, connected: false, was_connected: false, from_form: false,
            caps: Default::default() }
    }

    /// Sets the address as the user typed it.
    fn with_host(mut self, host: &str) -> Self {
        self.host = host.to_owned();
        self
    }

    /// A new session now, with the current request and number of displays (the old one ends first, so its UDP
    /// ports are free).
    fn restart(&mut self) {
        info!("new session for {} display(s)", self.displays);
        if let Some(s) = self.session.take() {
            s.shutdown();
        }
        self.rx = None;
        self.connected = false;
        self.caps = Default::default();
        self.retry_due = Some(Instant::now());
    }

    /// The display `index` of the Mac shows `w`x`h` pixels: keeps it within 4K. With one display, asks once for
    /// a smaller mode; with two (Apple's viewer never resizes them) or after a refusal, only warns (once per mode).
    fn check_cap(&mut self, index: usize, w: u32, h: u32) {
        let can_ask = self.displays == 1 && index == 0 && self.session.is_some();
        match self.caps[index].size(w, h, can_ask) {
            macs::CapStep::Nothing => {}
            macs::CapStep::Ask((pw, ph)) => {
                info!("Mac {}: mode {w}x{h} is above 4K; asking for {pw}x{ph}", self.host);
                let req = DisplayRequest::for_pixels(pw, ph, 2.0);
                if let Some(s) = &self.session {
                    s.resize(req);
                }
            }
            macs::CapStep::Warn(w, h) => warn!("Mac {}: mode {w}x{h} is above 4K; the Frame cannot decode it. \
                Choose {}x{} or less in the Mac's Displays settings", self.host, macs::CAP.0, macs::CAP.1),
        }
    }

    /// The warning for the menu: the first display of the Mac that stays above 4K.
    fn too_big(&self) -> Option<String> {
        self.caps.iter().find_map(|c| c.warning()).map(|(w, h)| macs::too_big_text(w, h))
    }

    /// Takes the new pictures of every display into `store`. Display 2's tiles come after display 1's: the
    /// canvas is both displays side by side, one column of tiles each.
    fn take_frames(s: &Session, store: &TileStore) {
        // Display 2's tiles start after display 1's (Apple: 4 tiles per display in every answer seen).
        let per_display = s.display_canvas(0).map_or(4, |c| c.2 as usize).max(1);
        for d in 0..2 {
            let Some(frames) = s.display_frames(d) else { break };
            for (t, p) in frames.take() {
                store.put(t + d * per_display, p);
            }
        }
    }

    /// Handles the session's events; reconnects when it is time.
    fn poll(&mut self, store: &TileStore) -> LiveNews {
        let mut news = LiveNews::default();
        if self.retry_due.is_some_and(|t| Instant::now() >= t) {
            self.retry_due = None;
            info!("reconnecting");
            let cfg = session::Config { resumed: true, ..self.cfg.clone() };
            let (session, rx) = crate::start_session(cfg, self.request, self.displays);
            (self.session, self.rx) = (Some(session), Some(rx));
            self.connected = false;
            self.caps = Default::default();
            news.restarted = true;
        }
        let events: Vec<Event> = self.rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for ev in events {
            match ev {
                Event::Frame => {
                    if let Some(s) = &self.session {
                        Self::take_frames(s, store);
                    }
                    self.reconnector.video();
                }
                Event::Canvas { width, height } => {
                    info!("canvas {width}x{height}");
                    store.set_canvas(width, height);
                    // With two displays the canvas is both side by side: check each display alone.
                    let (w, h) = self.session.as_ref().filter(|_| self.displays > 1)
                        .and_then(|s| s.display_canvas(0)).map_or((width, height), |(w, h, _)| (w, h));
                    self.check_cap(0, w, h);
                    if self.displays > 1
                        && let Some((w, h, _)) = self.session.as_ref().and_then(|s| s.display_canvas(1))
                    {
                        self.check_cap(1, w, h);
                    }
                }
                Event::Connected => {
                    info!("{}", if self.reconnector.reconnecting() { "reconnected" } else { "connected" });
                    self.reconnector.connected();
                    (self.connected, self.was_connected) = (true, true);
                    news.connected = true;
                }
                Event::Cursor(c) => news.cursors.push(c),
                Event::Reconfigure => {
                    if let Some(s) = self.session.as_ref().filter(|_| self.displays == 1) {
                        s.resize(self.request);
                    }
                }
                Event::Closed(m) => self.end(m.unwrap_or_else(|| "closed by the host".into()), false, &mut news),
                Event::Lost(m) => self.end(m, true, &mut news),
            }
        }
        news
    }

    fn end(&mut self, reason: String, retryable: bool, news: &mut LiveNews) {
        match self.reconnector.ended(retryable) {
            OnEnd::Retry(delay) => {
                warn!("{reason}; reconnecting in {} s", delay.as_secs());
                self.connected = false;
                // Joins the old threads, so the UDP ports are free for the next session.
                if let Some(s) = self.session.take() {
                    s.shutdown();
                }
                self.rx = None;
                self.retry_due = Some(Instant::now() + delay);
            }
            OnEnd::Exit => news.ended = Some(reason),
            OnEnd::GiveUp => news.ended = Some(format!("gave up reconnecting after 10 minutes without video ({reason})")),
        }
        if news.ended.is_some()
            && let Some(s) = self.session.take()
        {
            s.shutdown();
        }
    }
}

/// Fills the options the user did not type (`typed` says which they did) from the saved settings.
pub fn apply_settings(a: &mut XrArgs, typed: &dyn Fn(&str) -> bool, s: &Settings) {
    use clap::ValueEnum;
    fn pick<T: ValueEnum>(s: &Settings, key: &str) -> Option<T> {
        s.get_str(key).and_then(|v| T::from_str(v, true).ok())
    }
    let num = |key: &str, field: &mut f32| {
        if !typed(key) && let Some(v) = s.get::<f32>(key).filter(|v| v.is_finite()) {
            *field = v;
        }
    };
    num("width_m", &mut a.width_m);
    num("distance_m", &mut a.distance_m);
    num("dual_width_m", &mut a.dual_width_m);
    num("dual_distance_m", &mut a.dual_distance_m);
    num("height_m", &mut a.height_m);
    num("cursor_scale", &mut a.cursor_scale);
    num("curve", &mut a.curve);
    a.curve = crate::steamvr::curve(a.curve);
    num("scroll_speed", &mut a.scroll_speed);
    if !typed("reverse_scroll") && let Some(v) = s.get::<bool>("reverse_scroll") {
        a.reverse_scroll = v;
    }
    if !typed("stats_panel") && let Some(v) = s.get::<bool>("stats_panel") {
        a.stats_panel = v;
    }
    if !typed("keyboard_panel") && let Some(v) = s.get::<bool>("keyboard_panel") {
        a.keyboard_panel = v;
    }
    if !typed("full_canvas_copy") && let Some(v) = s.get::<bool>("full_canvas_copy") {
        a.full_canvas_copy = v;
    }
    // A number, or "arc" (or nothing) for the arc around the user.
    a.side_angle_deg = s.get::<f32>("side_angle_deg").filter(|v| v.is_finite());
    if let Some(v) = s.get::<bool>("smear_after_loss") {
        a.smear_after_loss = v;
    }
    if !typed("measure") && let Some(v) = s.get::<bool>("measure") {
        a.measure = v;
    }
    if !typed("mac_fps_30") && let Some(v) = s.get::<bool>("mac_fps_30") {
        a.mac_fps_30 = v;
    }
    if !typed("wheel_clicks") && let Some(v) = s.get::<u32>("wheel_clicks").filter(|v| (1..=50).contains(v)) {
        a.wheel_clicks = v;
    }
    if !typed("layout") && let Some(v) = pick(s, "layout") {
        a.layout = v;
    }
    if !typed("resolution") && let Some(v) = s.get_str("resolution").and_then(|v| v.parse().ok()) {
        a.resolution = v;
    }
    for (key, field) in [("keyboard_layout", &mut a.keyboard_layout), ("keyboard_variant", &mut a.keyboard_variant)] {
        if !typed(key) && let Some(v) = s.get_str(key) {
            *field = v.to_owned();
        }
    }
    if a.clip_dir.is_none() {
        if a.host.is_none() {
            a.host = s.get_str("host").map(str::to_owned);
        }
        if a.user.is_none() {
            a.user = s.get_str("user").map(str::to_owned);
        }
    }
}

/// The Mac's address and options for a session.
fn mac_args(a: &XrArgs, host: String, user: String, req: DisplayRequest) -> crate::MacArgs {
    crate::MacArgs { host, user, port: a.port, share_ports: true, pixels: req.backing(), scale: req.scale,
        decode_threads: a.decode_threads, session: a.session.clone() }
}

/// A few words about a profile's options, for its card.
fn summary(s: &Server) -> String {
    format!("{}, {}, sound {}", if s.dual { "Two screens" } else { "One screen" },
        if s.separate { "own session" } else { "shared screen" }, if s.audio { "on" } else { "off" })
}

/// A profile with the default options.
fn new_profile(name: String, host: String) -> Server {
    Server { name, host, user: String::new(), separate: false, dual: false, resolution: Resolution::default(),
        audio: true, mic: false, side_angle_deg: None }
}

/// Writes the saved Macs to the settings file (no file: nothing).
fn persist(saved: &mut Option<(PathBuf, Settings)>, servers: &[Server]) {
    if let Some((path, s)) = saved.as_mut() {
        s.set_servers(servers);
        if let Err(e) = s.save(path) {
            warn!("settings: {e:#}");
        }
    }
}

/// Changes the saved profile of the Mac in use (`host`, `user`) and saves the file.
fn update_active(servers: &mut [Server], saved: &mut Option<(PathBuf, Settings)>, args: &XrArgs,
    change: impl FnOnce(&mut Server)) {
    let (Some(host), Some(user)) = (args.host.as_deref(), args.user.as_deref()) else { return };
    if let Some(sv) = servers.iter_mut().find(|s| s.host == host && s.user == user) {
        change(sv);
        persist(saved, servers);
    }
}

/// Connect from the Connect page: the session starts with the typed password, which is then wiped from the form.
/// While adding, the new feed is pushed after the running ones; else it replaces them.
fn connect_now(form: &mut Option<ConnectForm>, feeds: &mut Vec<Feed>, args: &XrArgs, req: DisplayRequest,
    displays: u32) {
    let Some(f) = form.as_mut().filter(|f| !f.busy) else { return };
    if f.host.trim().is_empty() || f.user.trim().is_empty() || f.password.is_empty() {
        f.error = Some("Type the Mac, the account and the password.".into());
        return;
    }
    let mac = mac_args(args, f.host.trim().to_owned(), f.user.trim().to_owned(), req);
    // Each Mac has its own metrics file: the first free slot (a Mac that left frees its slot).
    let slot = if f.adding { free_stats_slot(feeds) } else { 1 };
    let stats = args.stats_json.as_deref().map(|p| stats_path(p, slot));
    match crate::session_config_with(&mac, std::mem::take(&mut f.password), stats) {
        Ok((mut cfg, _)) if f.adding && feeds.iter().filter_map(Feed::live_ref).any(|l| l.cfg.host == cfg.host) => {
            // The shared media ports need two addresses.
            wipe(&mut cfg.password);
            f.error = Some("This Mac is already in the session.".into());
        }
        Ok((cfg, request)) => {
            set_op(&cfg, args);
            info!("connecting to {}", mac.host);
            f.error = None;
            f.busy = true;
            let mut live = Live::start(cfg, request, displays, args.reconnect == crate::Toggle::On)
                .with_host(&mac.host);
            live.from_form = true;
            if f.adding {
                feeds.push(Feed::live(live).with_stats(args.stats_json.as_deref(), slot));
            } else {
                *feeds = vec![Feed::live(live).with_stats(args.stats_json.as_deref(), slot)];
            }
        }
        Err(e) => f.error = Some(format!("{e:#}")),
    }
}

/// The most Macs in one session (two fit on the canvas, ADR 0011).
const MAX_MACS: usize = 2;

/// "Add a Mac" is offered when only live Macs run (no test clips), at least one has a session, there is room for
/// one more, and the Connect page is not open already.
fn can_add_mac(feeds: usize, live: usize, session_up: bool, form_open: bool) -> bool {
    feeds >= 1 && live == feeds && feeds < MAX_MACS && session_up && !form_open
}

/// The words after a Mac's name in the menu.
fn mac_line_state(session_up: bool, connected: bool, was_connected: bool) -> &'static str {
    match (session_up, connected, was_connected) {
        (true, true, _) => "connected",
        (true, false, false) => "connecting",
        _ => "reconnecting",
    }
}

/// The name of a Mac in the menu: its saved profile's name, else its address.
fn mac_name(servers: &[Server], host: &str) -> String {
    servers.iter().find(|s| s.host == host && !s.name.is_empty()).map_or_else(|| host.to_owned(),
        |s| s.name.clone())
}

/// One menu line per feed.
fn mac_lines(feeds: &[Feed], servers: &[Server]) -> Vec<MacLine> {
    let mut clips = 0;
    feeds.iter().map(|f| match &f.source {
        Source::Clip(_) => {
            clips += 1;
            MacLine { name: format!("Test clips {clips}"), state: "playing".into(), warning: None }
        }
        Source::Live(l) => MacLine { name: mac_name(servers, &l.host), state: mac_line_state(l.session.is_some(),
            l.connected, l.was_connected).into(),
            warning: l.too_big() },
    }).collect()
}

/// Where the Mac keyboard types: "Mac 2: studio" for the focused Mac; None with one Mac.
fn typing_to(lines: &[MacLine], focus: usize) -> Option<String> {
    if lines.len() < 2 {
        return None;
    }
    let i = focus.min(lines.len() - 1);
    Some(format!("Mac {}: {}", i + 1, lines[i].name))
}

/// Removes the items at `gone` (indices of `items`, any order, repeats ignored), keeping the order of the rest.
fn remove_at<T>(items: &mut Vec<T>, gone: &[usize]) {
    let mut i = 0;
    items.retain(|_| {
        i += 1;
        !gone.contains(&(i - 1))
    });
}

/// Ends the sessions of the feeds at `gone` and removes them. The old password is wiped.
fn drop_feeds(feeds: &mut Vec<Feed>, gone: &[usize]) {
    for &i in gone {
        if let Some(live) = feeds.get_mut(i).and_then(Feed::live_mut) {
            if let Some(s) = live.session.take() {
                s.shutdown();
            }
            wipe(&mut live.cfg.password);
        }
    }
    remove_at(feeds, gone);
}

/// Mac 1 left and another Mac moved up: it is now the one for the mic and the saved settings.
fn set_primary(args: &mut XrArgs, feeds: &[Feed]) {
    if let Some(l) = feeds.first().and_then(Feed::live_ref) {
        info!("Mac 1 is now {}", l.host);
        args.host = Some(l.host.clone());
        args.user = Some(l.cfg.user.clone());
    }
}

/// Feeds were removed: the canvas and its converter are rebuilt from the feeds that are left, and routing starts
/// again (the feed numbers moved, so held buttons, held keys and cursor shapes would point to the wrong Mac).
fn after_removal<T>(router: &mut macs::Router, held_keys: &mut macs::HeldKeys, cursor_shapes: &mut Vec<CursorKind>,
    mac_layout: &mut Option<macs::MacLayout>, converter: &mut Option<T>) {
    *mac_layout = None;
    reset_routing(router, held_keys, cursor_shapes);
    drop(converter.take());
}

/// What pippin does with the pictures after a lost packet.
/// The menu's choices in a new session's operating point.
fn set_op(cfg: &session::Config, args: &XrArgs) {
    let mut op = cfg.op.lock();
    op.after_loss = after_loss(args.smear_after_loss);
    op.fps = mac_fps(args.mac_fps_30);
}

fn mac_fps(thirty: bool) -> pippin_core::session::Fps {
    if thirty { pippin_core::session::Fps::Thirty } else { pippin_core::session::Fps::Sixty }
}

fn after_loss(smear: bool) -> pippin_core::session::AfterLoss {
    if smear { pippin_core::session::AfterLoss::Conceal } else { pippin_core::session::AfterLoss::Idr }
}

/// The name clap uses for a value (`dual`, `fixed`, ...).
fn value_name<T: clap::ValueEnum>(v: T) -> String {
    v.to_possible_value().map(|p| p.get_name().to_owned()).unwrap_or_default()
}

/// Starts a feed of test clips (band0.hevc, band1.hevc, ...) from `dir`.
fn start_clips(dir: &std::path::Path, fps: f64, times: &Arc<DecodeTimes>) -> Result<Feed> {
    let mut files = Vec::new();
    for i in 0.. {
        let f = dir.join(format!("band{i}.hevc"));
        if !f.exists() {
            break;
        }
        files.push(f);
    }
    if files.is_empty() {
        bail!("no band0.hevc in {}", dir.display());
    }
    // One fast core per tile, like the stage 1 soak (cores 2, 3, 4, 7). Two clip sources use the same cores.
    let cpus = [2usize, 3, 4, 7].iter().map(|&c| vec![c]).collect();
    let n = files.len() as u32;
    let store = Arc::new(TileStore::default());
    let player = ClipPlayer::start(ClipOptions { files, fps, threads_per_tile: 1, cpus }, store.clone(), times.clone())?;
    Ok(Feed::new(Source::Clip(player), store, Some(n)))
}

pub fn main(mut args: XrArgs, mut saved: Option<(PathBuf, Settings)>) -> Result<()> {
    // Saved Macs (bookmarks), newest first.
    let mut servers: Vec<Server> = saved.as_ref().map(|(_, s)| s.servers()).unwrap_or_default();
    // Saved passwords (ADR 0008): next to the settings file; none with --no-settings.
    let vault_path: Option<PathBuf> = saved.as_ref().map(|(p, _)| p.with_file_name("vault"));
    let mut vault_list: Vec<(String, String)> = vault_path.as_deref().map(|p| Vault::load(p).list()).unwrap_or_default();
    // A password to seal once the Mac accepts it (host, account, PIN, password), and a PIN being checked.
    let mut pending_save: Option<(String, String, Zeroizing<String>, Zeroizing<String>)> = None;
    let mut unlock: Option<(Unlock, DisplayRequest)> = None;
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    if let Some(p) = &args.dump_hevc {
        // SAFETY: set before any session thread starts; pippin reads it when a decoder starts.
        unsafe { std::env::set_var("PIPPIN_DUMP_HEVC", p) };
    }
    let times = Arc::new(DecodeTimes::default());
    let mut ended = false;

    // The XR session first: if SteamVR is not there, fail before asking for a password.
    let mut xr = Xr::new("ScreenPane")?;
    let mut converter: Option<Converter> = None;
    let panels = match args.layout {
        LayoutKind::Single => 1,
        LayoutKind::Dual => 2,
    };
    let mut sizes = ScreenSizes { single: (args.width_m, args.distance_m),
        dual: (args.dual_width_m, args.dual_distance_m) };
    let (w, d) = if panels > 1 { sizes.dual } else { sizes.single };
    // Mac displays per Mac (the menu's one or two screens). The panels in `arrangement` follow the canvas: one per
    // column of all Macs together (ADR 0011).
    let mut displays_per_mac = panels;
    let mut arrangement = Arrangement { yaw: 0.0, height_m: args.height_m, distance_m: d,
        width_m: w * panels as f32, panels, gap_m: 0.02, side_angle_deg: args.side_angle_deg,
        curve: crate::steamvr::curve(args.curve) };
    let first_request = wanted_display(displays_per_mac, args.resolution);
    // pippin's per-second metrics go to a file the stats panel reads: --stats-json, else one in the runtime folder
    // (memory), removed at the end.
    crate::RENDER_CORE.store(!args.decode_on_all_cores, std::sync::atomic::Ordering::Relaxed);
    let own_stats = args.stats_json.is_none();
    if own_stats {
        let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("screenpane");
        if std::fs::create_dir_all(&dir).is_ok() {
            args.stats_json = Some(dir.join(format!("stats-{}.jsonl", std::process::id())));
        }
    }
    // Each Mac's feed reads its own file (`with_stats`). Display 2's metrics: pippin writes them next to
    // display 1's, as `<stem>-display2<ext>`.
    // The Wi-Fi link: read in a thread, started when the stats panel is first shown or debug logs are on.
    let mut wifi: Option<WifiWatch> = None;
    let mut seen_threads = std::collections::HashSet::new();
    let mut drop_rates = Rates::default();
    let mut wifi_logged: Option<Instant> = None;
    // The Frame's numbers once a second, next to the Macs' metrics files (`<stem>-frame<ext>`), to line up a loss
    // or a slow second with what the Frame saw (Wi-Fi drops, socket drops, CPU, frame time) by `t`.
    let mut frame_stats: Option<std::fs::File> = None;
    let mut rx_packets: Option<(u64, Instant)> = None;
    // The Frame's own numbers (CPU, Wi-Fi); each Mac's session numbers are in its feed.
    let mut history = History::default();
    // The computer on the USB cable (checked every 2 s while the Connect page is open), and whether the Mac of
    // the session is reached by Wi-Fi (checked every 10 s): (Mac, when, by Wi-Fi).
    let mut usb: (Option<std::net::Ipv4Addr>, Option<Instant>) = (None, None);
    let mut route: Option<(std::net::Ipv4Addr, Instant, bool)> = None;
    let mut cpu = Cpu::default();
    let mut stats_on = args.stats_panel;
    // The menu's Debug tab chose detailed (true) or normal (false) logs: saved as `log`.
    let mut log_choice: Option<bool> = None;
    let mut stats_view: Option<(StatsView, MenuRenderer)> = None;
    let mut stats_dirty = false;
    // The keyboard panel (own layer): shown or not, its views, place (None: worked out when first shown), mover,
    // and the ray on it, as for the menu.
    let mut keyboard_on = args.keyboard_panel;
    // With `--steamvr-keyboard` the SteamVR keyboard (ADR 0012) takes the place of our panel. Its on/off state is
    // `sv_keyboard_on`; the menu's Keyboard button shows either state.
    let sv_keyboard = args.steamvr_keyboard;
    let mut sv_keyboard_on = false;
    let mut keyboard_view: Option<(KeyboardView, MenuRenderer)> = None;
    // The dashboard tab (ADR 0012, step 6). `screens_hidden` is never saved: we always start with the screens shown.
    let mut tab = crate::steamvr::Tab::new(&mut xr);
    let mut screens_hidden = false;
    let mut keyboard_place: Option<Arrangement> = None;
    let mut keyboard_mover = Mover::default();
    let mut kb_pointer: Option<(f32, f32)> = None;
    let mut kb_pressed = false;
    let mut kb_ptr = Pointer::new(PointerConfig { scroll_clicks_per_s: args.scroll_speed, ..Default::default() });
    let mut kb_ptr_at: Option<(u16, u16)> = None;
    let mut kb_ptr_buttons = 0u8;
    let mut kb_hand: Option<usize> = None;

    let mut feeds: Vec<Feed> = match &args.clip_dir {
        Some(dir) => {
            let mut feeds = vec![start_clips(dir, args.clip_fps, &times)?];
            if let Some(dir2) = &args.clip_dir2 {
                feeds.push(start_clips(dir2, args.clip_fps, &times)?);
            }
            feeds
        }
        None => {
            // pippin's decoder thread inherits this mask: keep it off the slow cores.
            if let Err(e) = pin_current_thread(&FRAME_FAST_CPUS) {
                warn!("{e:#}");
            }
            use std::io::IsTerminal;
            let known = args.host.is_some() && args.user.is_some();
            let terminal = match args.password_prompt {
                PasswordPrompt::Terminal => true,
                PasswordPrompt::Xr => false,
                PasswordPrompt::Auto => known && std::io::stdin().is_terminal(),
            };
            if terminal {
                let mac = mac_args(&args, args.host.clone().context("give a Mac host, or --clip-dir")?,
                    args.user.clone().context("give --user")?, first_request);
                let mut macs = vec![(mac.clone(), args.stats_json.clone())];
                if let Some(host) = args.second_host.clone() {
                    // Two Macs (ADR 0011): both share the media ports (`mac_args` sets that).
                    let user = args.second_user.clone().unwrap_or_else(|| mac.user.clone());
                    macs = vec![(mac.clone(), args.stats_json.clone()), (crate::MacArgs { host, user, ..mac },
                        args.stats_json.as_deref().map(crate::second_path))];
                }
                // Both passwords first, so that the logs of the first session do not hide the second prompt.
                let mut configs = Vec::new();
                for (mac, stats) in &macs {
                    configs.push(crate::session_config(mac, stats.clone())?);
                }
                if let [a, b] = configs.as_slice()
                    && a.0.host == b.0.host
                {
                    bail!("both Macs have the address {}: the shared media ports need two addresses", a.0.host);
                }
                configs.into_iter().zip(&macs).enumerate().map(|(i, ((cfg, request), (mac, _)))| {
                    set_op(&cfg, &args);
                    Feed::live(Live::start(cfg, request, displays_per_mac, args.reconnect == crate::Toggle::On)
                        .with_host(&mac.host)).with_stats(args.stats_json.as_deref(), i + 1)
                }).collect()
            } else {
                if args.second_host.is_some() {
                    warn!("--second-host needs both passwords on the terminal (--password-prompt terminal): \
                        ignored; add the second Mac with the menu (Add a Mac)");
                }
                info!("waiting for the password on the Connect page");
                Vec::new()
            }
        }
    };
    // The Connect page, while there is no Mac (password typed in XR).
    let mut form = feeds.is_empty()
        .then(|| ConnectForm::new(&args, displays_per_mac == 2, args.resolution, None));
    let mut cursor_scale = args.cursor_scale;
    // Scrolling: a factor on the stick speed and the wheel clicks (menu Input tab), and the direction.
    let mut scroll_factor = 1.0f32;
    let mut scroll_reverse = args.reverse_scroll;

    let hid = match args.keyboard {
        Devices::Auto => Some(Hid::start(HidOptions {
            layout: KeyboardLayout { model: args.keyboard_model.clone(), layout: args.keyboard_layout.clone(),
                variant: args.keyboard_variant.clone(), options: args.keyboard_options.clone() },
            keyboards: true,
            mice: true,
        })?),
        Devices::Off => None,
    };
    let mut mouse = Mouse::default();
    let mut mouse_used: Option<Instant> = None;
    let mut last_pos: Option<(u16, u16)> = None;
    let mut keys_sent = 0u32;

    let mut mover = Mover::default();
    // The stats panel's place (None: next to the screens, worked out when it is shown) and its own mover.
    let mut stats_place: Option<Arrangement> = None;
    let mut stats_mover = Mover::default();
    let mut resolution = args.resolution;
    // The menu: open or not, the left menu button last frame, the pointer on it.
    let mut menu_open = args.menu_open;
    let mut menu_button = false;
    // The controller's keyboard button: its state, and a press that the next loop turn handles as the menu's button.
    let mut keyboard_button = false;
    let mut keyboard_pressed = false;
    let mut menu: Option<(Menu, MenuRenderer)> = None;
    let pointer_config = PointerConfig { scroll_clicks_per_s: args.scroll_speed, ..Default::default() };
    let mut menu_pointer: Option<(f32, f32)> = None;
    let mut menu_pressed = false;
    // The menu has its own steady pointer (trigger freeze and tremor filter, like the Mac screen): egui only
    // counts a click if the pointer stays put between press and release.
    let mut menu_ptr = Pointer::new(pointer_config);
    let mut menu_ptr_at: Option<(u16, u16)> = None;
    let mut menu_ptr_buttons = 0u8;
    let mut menu_hand: Option<usize> = None;
    // The menu's own place once its move bar was used (None: below the screens, `menu_panel`); `menu_moving` is the
    // menu's `moving()` of the last frame, `menu_grab` the hand's distance and the panel point it holds.
    let mut menu_place: Option<Screen> = None;
    let mut menu_moving = false;
    let mut menu_grab: Option<(f32, (f32, f32))> = None;
    let mut last_dt = 0.0f32;
    let mut last_head = None;
    // The cursor shape of each feed (the drawn one is the focused feed's), the pointer routing to the Macs, the
    // keys that are down and the Mac of the last pointer event (ADR 0011).
    let mut cursor_shapes: Vec<CursorKind> = Vec::new();
    // XR cursor ids (`macs::cursor_id`) of the Mac's empty (0x0) shapes, which hide the pointer. The Mac can later
    // send only the id, and pippin may no longer have the shape for it.
    let mut hiding_ids: std::collections::HashSet<u32> = Default::default();
    let mut router = macs::Router::default();
    let mut held_keys = macs::HeldKeys::default();
    let mut routed_to: Option<usize> = None;
    let mut last_hidden_why: Option<&str> = None;
    // The microphone to the Mac (ADR 0010): its pairing is saved next to the passwords.
    let mic_saved = saved.as_ref().and_then(|(_, s)| s.get::<bool>("mic")).unwrap_or(false);
    let mut mic = Mic::new(mic_saved, vault_path.clone());
    // The display size last asked for, and how many displays.
    let mut asked = (first_request, displays_per_mac);
    let start = Instant::now();
    // Where each feed is on the canvas (ADR 0011); kept across frames.
    let mut mac_layout: Option<macs::MacLayout> = None;
    let mut second = Instant::now();
    let (mut frames, mut wanted, mut drawn) = (0u32, 0u32, 0u32);
    let mut timings = Timings::default();
    let mut exit_asked = false;
    let mut pointer = Pointer::new(pointer_config);
    let mut pointer_events = 0u32;
    let mut last_hands = [screenpane_input::Hand::default(); 2];
    let mut snapshot_done = false;
    // The live session in use was started from the Connect page; it ended (back to the page).
    let mut from_page = form.is_some();

    loop {
        let timed_out = args.seconds > 0 && start.elapsed() >= Duration::from_secs(args.seconds);
        cursor_shapes.resize(feeds.len(), CursorKind::Dot);
        // Live session: events, reconnects, cursor shapes. Feeds that ended are removed after the loop (the loop
        // indexes `cursor_shapes` and `held_keys` by feed).
        let mut gone: Vec<usize> = Vec::new();
        // Why a Mac that was in the session (not the one being added) ended.
        let mut ended_reason: Option<String> = None;
        for (fi, feed) in feeds.iter_mut().enumerate() {
            let Feed { source: Source::Live(live), store, .. } = feed else { continue };
            let news = live.poll(store);
            if news.connected && live.from_form {
                live.from_form = false;
                if let Some(mut f) = form.take() {
                    // Connected from the Connect page: remember where (a saved Mac, newest first), forget the
                    // password.
                    let server = f.server();
                    let at = f.profile.filter(|&i| servers.get(i).is_some_and(|sv| sv.host == server.host))
                        .or_else(|| servers.iter().position(|s| s.host == server.host && s.user == server.user));
                    if let Some(i) = at {
                        servers.remove(i);
                    }
                    servers.insert(0, server);
                    servers.truncate(MAX_SERVERS);
                    persist(&mut saved, &servers);
                    if let (Some((host, user, pin, password)), Some(path)) = (pending_save.take(), vault_path.clone())
                    {
                        vault_list.retain(|k| !(k.0 == host && k.1 == user));
                        vault_list.push((host.clone(), user.clone()));
                        std::thread::spawn(move || match Vault::load(&path).store(&host, &user, &pin, &password) {
                            Ok(()) => info!("password saved for {user}@{host} (encrypted with the PIN)"),
                            Err(e) => warn!("saving the password: {e:#}"),
                        });
                    }
                    wipe(&mut f.pin);
                    if fi == 0 {
                        // Mac 1 is the one for the mic and the saved settings.
                        args.host = Some(std::mem::take(&mut f.host).trim().to_owned());
                        args.user = Some(std::mem::take(&mut f.user).trim().to_owned());
                    }
                    wipe(&mut f.password);
                    menu_open = false;
                }
            }
            if let Some(reason) = news.ended {
                warn!("session of Mac {} ended: {reason}", fi + 1);
                gone.push(fi);
                if live.from_form {
                    // Not connected yet (a wrong password, the Mac is not there): the reason goes to the page. The
                    // other Macs keep running.
                    let f = form.get_or_insert_with(|| ConnectForm::new(&args, displays_per_mac == 2,
                        resolution, None));
                    wipe(&mut f.password);
                    wipe(&mut f.pin);
                    pending_save = None;
                    f.error = Some(reason);
                    f.busy = false;
                    f.focus = Field::Password;
                } else {
                    ended_reason = Some(reason);
                }
            }
            if news.restarted {
                // The Mac forgot held keys and buttons with the old session.
                let _ = mouse.release(0);
                pointer = Pointer::new(pointer_config);
                pointer.set_scroll_speed(args.scroll_speed * scroll_factor);
                router.reset();
                held_keys.forget_mac(fi);
            }
            for c in news.cursors.into_iter().filter(|_| !gone.contains(&fi)) {
                let id = macs::cursor_id(fi, c.cache_id);
                cursor_shapes[fi] = match (c.width, c.height, &c.rgba) {
                    // A real empty picture: the Mac hid its pointer.
                    (0, _, Some(_)) | (_, 0, Some(_)) => {
                        hiding_ids.insert(id);
                        CursorKind::Hidden
                    }
                    (w, h, Some(rgba)) if c.fresh || !xr.has_cursor_shape(id) => {
                        let hot = (c.hotspot.0.min(w - 1) as u32, c.hotspot.1.min(h - 1) as u32);
                        match xr.set_cursor_shape(id, w as u32, h as u32, hot, rgba) {
                            Ok(()) => CursorKind::Mac(id),
                            Err(e) => {
                                debug!("cursor shape: {e:#}");
                                CursorKind::Dot
                            }
                        }
                    }
                    // Only the id (pippin had no picture for it): our copy, else our dot. Never hide here: that
                    // hid the pointer for good after pippin's cache was full (2026-12-10).
                    _ if xr.has_cursor_shape(id) => CursorKind::Mac(id),
                    _ if hiding_ids.contains(&id) => CursorKind::Hidden,
                    _ => {
                        debug!("cursor id {:#x} has no picture; drawing the dot", c.cache_id);
                        CursorKind::Dot
                    }
                };
            }
        }
        if !gone.is_empty() {
            let first_gone = gone.contains(&0);
            drop_feeds(&mut feeds, &gone);
            after_removal(&mut router, &mut held_keys, &mut cursor_shapes, &mut mac_layout, &mut converter);
            if feeds.is_empty() {
                // No Mac is left. A form that was adding has nothing to add to now.
                if let Some(f) = form.as_mut() {
                    f.adding = false;
                }
                if let Some(reason) = ended_reason {
                    if args.password_prompt == PasswordPrompt::Xr || from_page {
                        // Back to the Connect page with the reason (a wrong password, the Mac went away).
                        let f = form.get_or_insert_with(|| ConnectForm::new(&args, displays_per_mac == 2,
                            resolution, None));
                        wipe(&mut f.password);
                        wipe(&mut f.pin);
                        pending_save = None;
                        f.error = Some(reason);
                        f.busy = false;
                        f.focus = Field::Password;
                    } else {
                        ended = true;
                    }
                }
            } else {
                info!("{} Mac(s) left in the session", feeds.len());
                if first_gone {
                    set_primary(&mut args, &feeds);
                }
            }
        }
        if form.is_some() {
            menu_open = true; // the Connect page stays up until connected
        }
        if (STOP.load(Ordering::Relaxed) || timed_out || ended) && !exit_asked {
            info!("stopping");
            exit_asked = true;
            xr.request_exit()?;
        }
        match xr.poll()? {
            Status::Exit => break,
            Status::Idle => {
                if exit_asked {
                    break; // never got a running session: nothing to end
                }
                std::thread::sleep(Duration::from_millis(50));
                timings.last = None; // the sleep is not work
                let _ = log_second(&mut second, &feeds, &times, &mut frames, &mut wanted, &mut drawn, &mut timings);
                continue;
            }
            Status::Running => {}
        }

        for feed in feeds.iter_mut() {
            for (tile, pic) in feed.store.take() {
                if feed.pending.len() <= tile {
                    feed.pending.resize_with(tile + 1, || None);
                }
                feed.pending[tile] = Some(pic);
            }
            if let Some(first) = feed.pending.iter().flatten().next()
                && first.layout != Layout::Planar
            {
                bail!("picture layout {:?}: only planar 4:4:4 is supported", first.layout);
            }
            // Canvas columns from the feed's first pictures (and its live canvas size).
            if let Some(cols) = feed_columns(feed) {
                feed.columns = cols;
            }
        }
        // One canvas for all feeds, side by side (a feed without a picture yet has no columns).
        let per_feed: Vec<Vec<Column>> = feeds.iter().map(|f| f.columns.clone()).collect();
        if let Some(ml) = macs::combine(&per_feed)
            && let Some(layout) = CanvasLayout::new(&ml.columns)
        {
            let height = layout.height();
            if converter.as_ref().is_none_or(|c| c.layout() != layout) {
                info!("canvas layout {layout:?}");
                drop(converter.take()); // free the old Vulkan objects first
                let mut conv = Converter::new(xr.vk(), layout)?;
                conv.partial = !args.full_canvas_copy;
                converter = Some(conv);
                let max = xr.max_swapchain();
                if max.0 > 0 && layout.canvas_width() > max.0 {
                    let widths: Vec<u32> = ml.spans.iter().map(|s| s.width).collect();
                    warn!("the canvas is {}x{}, wider than the runtime's maximum swapchain ({}x{}); Mac widths: \
                        {widths:?}", layout.canvas_width(), height, max.0, max.1);
                }
                let rects: Vec<_> = (0..layout.columns().len()).filter_map(|i| layout.column_rect(i)).collect();
                xr.ensure_columns((layout.canvas_width(), height), &rects)?;
                // The new canvas is black and a Mac sends only the bands that change: ask every Mac for a keyframe.
                info!("new canvas layout: asking every Mac for a keyframe");
                for session in feeds.iter().filter_map(Feed::session) {
                    session.request_keyframe();
                }
            }
            // One panel per canvas column (all Macs together), each as wide as a panel of the menu's size.
            let columns = layout.columns().len() as u32;
            if columns != arrangement.panels {
                info!("{columns} screen(s) on the canvas");
                sizes.switch(&mut arrangement, columns);
            }
            // Tiles of a display that is gone (two displays, then one) do not fit the canvas.
            for (feed, span) in feeds.iter_mut().zip(&ml.spans) {
                feed.pending.truncate(span.tiles);
            }
            mac_layout = Some(ml);
        }

        // The screens for this frame.
        // Two displays: each panel shows its own column (they can differ in size).
        let screen: Option<Surface> = converter.as_ref().map(|c| {
            let l = c.layout();
            let regions: Vec<_> = (0..l.columns().len()).filter_map(|i| l.column_rect(i)).collect();
            arrangement.surface_regions((l.canvas_width(), l.height()), &regions)
        });
        // The Mac the microphone goes to: the one we are connected to.
        // (Not while the Connect page is for the first Mac; while adding, Mac 1 is still in the session.)
        let mic_host: Option<String> = (feeds.iter().any(Feed::is_live) && form.as_ref().is_none_or(|f| f.adding))
            .then(|| args.host.clone()).flatten();
        mic.update(mic_host.as_deref());
        // The menu's Mic tab is open on a text field: typed keys go there.
        let mic_typing =
            menu_open && menu.as_ref().is_some_and(|(m, _)| m.mic_tab()) && mic.typing(mic_host.as_deref());
        // Keyboard and mouse: keys go to the Mac (or to a text field of the menu); the mouse moves the same pointer
        // as the controller.
        let mut typed: Vec<TextKey> = Vec::new();
        let spans = mac_layout.as_ref().map(|l| l.spans.as_slice()).unwrap_or(&[]);
        if let Some(hid) = &hid {
            for ev in hid.events().try_iter() {
                let mut pointer_ev: Vec<PointerEvent> = Vec::new();
                match (ev, screen.as_ref()) {
                    // Hidden screens: the Mac gets nothing (held keys and buttons were let go when they went).
                    _ if screens_hidden => {}
                    (HidEvent::Key { down: true, keysym }, _) if form.is_some() || mic_typing => {
                        if let Some(k) = screenpane_ui::text_key(keysym) {
                            typed.push(k);
                        }
                    }
                    (HidEvent::Key { .. }, _) if form.is_some() || mic_typing => {}
                    (HidEvent::Key { down, keysym }, _) => {
                        keys_sent += 1;
                        // Keys go to the focused Mac; a key-up to the Mac of its key-down.
                        let mac = held_keys.target(down, keysym, router.focus());
                        if let Some(session) = feeds.get(mac).and_then(Feed::session) {
                            session.key(down, keysym);
                        }
                    }
                    (HidEvent::Motion { dx, dy }, Some(s)) => {
                        let mouse_px = args.mouse_speed * asked.0.scale as f32 / 2.0;
                        pointer_ev.extend(mouse.motion(s.canvas, dx, dy, mouse_px, pointer.buttons()));
                    }
                    (HidEvent::Button { button, down }, Some(s)) => {
                        pointer_ev.extend(mouse.button(s.canvas, button, down, pointer.buttons()));
                    }
                    (HidEvent::Wheel(n), Some(s)) => {
                        let n = n * wheel_clicks(args.wheel_clicks, scroll_factor) as i32;
                        pointer_ev.extend(mouse.wheel(s.canvas, if scroll_reverse { -n } else { n }, pointer.buttons()));
                    }
                    (HidEvent::Forwarding(false), _) => pointer_ev.extend(mouse.release(pointer.buttons())),
                    _ => {}
                }
                for ev in pointer_ev {
                    pointer.follow((ev.x, ev.y));
                    mouse_used = Some(Instant::now());
                    last_pos = Some((ev.x, ev.y));
                    pointer_events += 1;
                    send_pointer(&feeds, &mut router, spans, &mut routed_to, &ev);
                }
            }
        }
        // The drawn cursor is the focused Mac's.
        let cursor_shape = cursor_shapes.get(router.focus()).copied().unwrap_or(CursorKind::Dot);
        // On the menu: a small dot where the menu pointer is.
        let menu_cursor = match (menu_open, menu_pointer) {
            (true, Some(uv)) => {
                let p = menu_place.unwrap_or_else(|| menu_panel(&arrangement));
                Some(CursorDraw { at: p.point(uv, 0.004), yaw: p.yaw, shape: None })
            }
            _ => None,
        };
        // Why the Mac's pointer is not drawn (logged when it changes, to explain a pointer that is gone).
        let mut hidden_why: Option<&str> = None;
        let cursor = menu_cursor.or_else(|| screen.as_ref().and_then(|s| {
            let Some(pos) = last_pos else {
                hidden_why = Some("no pointer position yet");
                return None;
            };
            let aimed = last_hands.iter().any(|h| h.ray.is_some_and(|r| s.hit(&r).is_some()));
            let moused = mouse_used.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
            hidden_why = if !(aimed || moused) {
                Some("no controller on the screens and no mouse use for 5 s")
            } else if mover.grabbing().is_some() {
                Some("a screen is held")
            } else if cursor_shape == CursorKind::Hidden {
                Some("the Mac hid its pointer (0x0 shape; macOS does this while typing)")
            } else {
                None
            };
            if hidden_why.is_some() {
                return None;
            }
            let uv = (pos.0 as f32 / s.canvas.0 as f32, pos.1 as f32 / s.canvas.1 as f32);
            // 5 mm in front of the screen, so it is never hidden by it.
            let Some((i, at)) = s.locate(uv, 0.005) else {
                hidden_why = Some("pointer position not on a screen");
                return None;
            };
            let panel = &s.panels[i];
            // The Mac's shape at the canvas scale (shape pixels taken as canvas pixels: unverified).
            let m_per_px = panel.width_m / ((panel.u_range.1 - panel.u_range.0) * s.canvas.0 as f32);
            let shape = match cursor_shape {
                CursorKind::Mac(id) => Some((id, m_per_px * cursor_scale)),
                _ => None,
            };
            // On a curved screen the cursor turns with the surface at that point.
            Some(CursorDraw { at, yaw: s.yaw_at(i, uv.0), shape })
        }));
        if hidden_why != last_hidden_why {
            match hidden_why {
                Some(why) => info!("pointer not drawn: {why} (at {last_pos:?}, shape {cursor_shape:?})"),
                None => info!("pointer drawn (at {last_pos:?}, shape {cursor_shape:?})"),
            }
            last_hidden_why = hidden_why;
        }
        // The Connect page offers the computer on the USB cable while that link is up.
        if form.is_some() && usb.1.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            let now = crate::netstats::usb_mac();
            if now != usb.0 {
                info!("USB cable network: {}", now.map_or("down".to_owned(), |a| format!("computer at {a}")));
            }
            usb = (now, Some(Instant::now()));
        }
        // The menu: draw it while open, then act on what was chosen.
        let mut actions = Vec::new();
        if std::mem::take(&mut keyboard_pressed) {
            actions.push(Action::MacKeyboard(!(keyboard_on || sv_keyboard_on)));
        }
        if menu_open && !screens_hidden {
            if menu.is_none() {
                match xr.ensure_menu(MENU_PX.0, MENU_PX.1).and_then(|(images, format, srgb)|
                    MenuRenderer::new(xr.vk(), format, srgb, MENU_PX, &images))
                {
                    Ok(r) => menu = Some((Menu::new(MENU_PX, 1.5), r)),
                    Err(e) => {
                        warn!("menu: {e:#}");
                        menu_open = false;
                    }
                }
            }
            if let Some((m, r)) = menu.as_mut() {
                let status = match feeds.first().map(|f| &f.source) {
                    Some(Source::Clip(_)) => "Test clips (no Mac)".to_owned(),
                    None => "Not connected".to_owned(),
                    Some(Source::Live(l)) => format!("{} {}", if l.session.is_some() { "Mac" } else { "Reconnecting to" },
                        args.host.as_deref().unwrap_or("?")),
                };
                let state = MenuState {
                    status,
                    dual: displays_per_mac == 2,
                    resolution,
                    width_m: arrangement.width_m / arrangement.panels as f32,
                    distance_m: arrangement.distance_m,
                    height_m: arrangement.height_m,
                    side_angle_deg: arrangement.side_angle_deg,
                    arc_angle_deg: arrangement.arc_angle_deg(),
                    curve: arrangement.curve,
                    cursor_scale,
                    stats_panel: stats_on,
                    debug_log: tracing::enabled!(target: "pippin_core::session::media", tracing::Level::DEBUG),
                    full_canvas_copy: args.full_canvas_copy,
                    smear_after_loss: args.smear_after_loss,
                    measure: args.measure,
                    mac_fps_30: args.mac_fps_30,
                    scroll_speed: scroll_factor,
                    scroll_reverse,
                    layouts: LAYOUTS.iter().map(|l| l.0).collect(),
                    layout: layout_index(&args.keyboard_layout, &args.keyboard_variant),
                    connect: form.as_ref().map(|f| f.state(&servers, &vault_list, usb.0)),
                    mic: mic.state(mic_host.as_deref()),
                    macs: mac_lines(&feeds, &servers),
                    can_add_mac: can_add_mac(feeds.len(), feeds.iter().filter(|f| f.is_live()).count(),
                        feeds.iter().any(|f| f.session().is_some()), form.is_some()),
                    keyboard_panel: keyboard_on || sv_keyboard_on,
                };
                let (a, mut f) = m.frame(&state, menu_pointer, menu_pressed, last_dt);
                actions = a;
                menu_moving = m.moving();
                if let Err(e) = xr.draw_menu(&mut |i| r.draw(i, &f.primitives, &mut f.textures_delta, f.pixels_per_point)) {
                    warn!("menu: {e:#}");
                }
                f.discard();
            }
        }
        // The keyboard panel: drawn while shown (it stays when the menu closes); its keys join the actions.
        if keyboard_on && !screens_hidden {
            if keyboard_view.is_none() {
                match xr.ensure_panel(UiPanel::Keyboard, KEYBOARD_PX.0, KEYBOARD_PX.1).and_then(|(images, format, srgb)|
                    MenuRenderer::new(xr.vk(), format, srgb, KEYBOARD_PX, &images))
                {
                    Ok(r) => keyboard_view = Some((KeyboardView::new(KEYBOARD_PX, 1.5), r)),
                    Err(e) => {
                        warn!("keyboard panel: {e:#}");
                        keyboard_on = false;
                    }
                }
            }
            if let Some((v, r)) = keyboard_view.as_mut() {
                let typing = typing_to(&mac_lines(&feeds, &servers), router.focus());
                let (a, mut f) = v.frame(typing.as_deref(), kb_pointer, kb_pressed, last_dt);
                actions.extend(a);
                if let Err(e) = xr.draw_panel(UiPanel::Keyboard, &mut |i| r.draw(i, &f.primitives,
                    &mut f.textures_delta, f.pixels_per_point))
                {
                    warn!("keyboard panel: {e:#}");
                }
                f.discard();
            }
        } else if let Some((v, _)) = keyboard_view.as_mut() {
            // Not shown: nothing stays down on the Mac (Command of the app switcher).
            actions.extend(v.release());
        }
        // Text from the SteamVR keyboard goes to the Mac of the last pointer position, as complete presses. Not
        // while the Connect page or the Mic tab has a text field (they have their own keyboard). Never logged.
        for ev in xr.take_keyboard_events() {
            match ev {
                screenpane_openvr::KeyboardEvent::Closed => sv_keyboard_on = false,
                screenpane_openvr::KeyboardEvent::Text(_) if form.is_some() || mic_typing || !sv_keyboard_on => {}
                screenpane_openvr::KeyboardEvent::Text(text) => {
                    if let Some(session) = feeds.get(router.focus()).and_then(Feed::session) {
                        for (down, ks) in crate::steamvr::text_to_keys(&text) {
                            session.key(down, ks);
                        }
                        keys_sent += 1;
                    }
                }
            }
        }
        // The dashboard tab: its page, and what was clicked there.
        for a in tab.step(&mut xr, screens_hidden, last_dt) {
            match a {
                crate::steamvr::DashAction::Recentre => actions.push(Action::Recentre),
                crate::steamvr::DashAction::Quit => actions.push(Action::Quit),
                crate::steamvr::DashAction::ToggleScreens => {
                    let was = screens_hidden;
                    screens_hidden = !screens_hidden;
                    xr.set_hidden(screens_hidden);
                    let fx = crate::steamvr::hide_effects(was, screens_hidden);
                    if fx.release_input {
                        // The Mac must not keep a key or a button down: send the releases now.
                        for (keysym, mac) in held_keys.take_all() {
                            if let Some(session) = feeds.get(mac).and_then(Feed::session) {
                                session.key(false, keysym);
                            }
                        }
                        if pointer.buttons() != 0 || mouse.buttons() != 0 {
                            let _ = mouse.release(0);
                            pointer = Pointer::new(pointer_config);
                            pointer.set_scroll_speed(args.scroll_speed * scroll_factor);
                            if let Some((x, y)) = last_pos {
                                let spans = mac_layout.as_ref().map(|l| l.spans.as_slice()).unwrap_or(&[]);
                                send_pointer(&feeds, &mut router, spans, &mut routed_to,
                                    &screenpane_input::PointerEvent { buttons: 0, x, y });
                            }
                        }
                    }
                    if fx.close_keyboard && sv_keyboard_on {
                        xr.hide_keyboard();
                        sv_keyboard_on = false;
                    }
                    if fx.keyframe {
                        for session in feeds.iter().filter_map(Feed::session) {
                            session.request_keyframe();
                        }
                    }
                }
            }
        }
        let mut new_pixels = false;
        let mut connect_requested = false;
        actions.extend(typed.into_iter().map(Action::Key));
        for a in actions {
            match a {
                // Never logged: they are what the user types (the password too).
                Action::Key(_) | Action::MacKey { .. } | Action::MacKeyEvent { .. } => {}
                a => info!("menu: {a:?}"),
            }
            match a {
                Action::Focus(f) => {
                    if let Some(form) = form.as_mut() {
                        form.focus = f;
                    }
                }
                Action::MacKeyboard(on) if sv_keyboard => {
                    if on {
                        let place = keyboard_place.unwrap_or_else(|| keyboard_layout(&arrangement));
                        match xr.show_keyboard(&keyboard_panel(&place)) {
                            Ok(()) => sv_keyboard_on = true,
                            Err(e) => warn!("SteamVR keyboard: {e:#}"),
                        }
                    } else {
                        xr.hide_keyboard();
                        sv_keyboard_on = false;
                    }
                }
                Action::MacKeyboard(on) => keyboard_on = on,
                // Complete presses, not through `held_keys`. Never logged (above).
                Action::MacKey { keysym, mods } => {
                    if let Some(session) = feeds.get(router.focus()).and_then(Feed::session) {
                        for (down, ks) in macs::key_presses(keysym, mods) {
                            session.key(down, ks);
                        }
                        keys_sent += 1;
                    }
                }
                // One raw event: the Mac's own keys (a down only) and Command held by the app switcher.
                Action::MacKeyEvent { down, keysym } => {
                    if let Some(session) = feeds.get(router.focus()).and_then(Feed::session) {
                        session.key(down, keysym);
                        keys_sent += u32::from(down);
                    }
                }
                Action::Key(k) if form.is_none() => mic.key(k, mic_host.as_deref()),
                Action::Key(k) => {
                    let mut connect = false;
                    if let Some(form) = form.as_mut().filter(|f| !f.busy) {
                        match k {
                            TextKey::Char(c) if form.field().chars().count() < 256 => form.field().push(c),
                            TextKey::Char(_) => {}
                            TextKey::Backspace => {
                                form.field().pop();
                            }
                            TextKey::Tab => form.focus = form.focus.next(),
                            TextKey::Enter => connect = true,
                        }
                    }
                    if connect {
                        connect_requested = true;
                    }
                }
                Action::Connect => connect_requested = true,
                Action::OpenProfile(i) | Action::EditProfile(i) => {
                    if let (Some(f), Some(sv)) = (form.as_mut(), servers.get(i)) {
                        f.load(sv, Some(i));
                        let key = (sv.host.clone(), sv.user.clone());
                        f.focus = if matches!(a, Action::EditProfile(_)) { Field::Name }
                            else if vault_list.contains(&key) { Field::Pin } else { Field::Password };
                    }
                }
                Action::NewProfile => {
                    if let Some(f) = form.as_mut() {
                        f.load(&new_profile(String::new(), String::new()), None);
                        f.focus = Field::Name;
                    }
                }
                Action::NewCableProfile => {
                    if let (Some(f), Some(ip)) = (form.as_mut(), usb.0) {
                        info!("new profile for the Mac on the USB cable: {ip}");
                        f.load(&new_profile("Mac on the USB cable".into(), ip.to_string()), None);
                        f.focus = Field::User;
                    }
                }
                Action::SaveProfile => {
                    if let Some(f) = form.as_mut() {
                        let server = f.server();
                        if server.host.is_empty() || server.user.is_empty() {
                            f.error = Some("Type the address and the account.".into());
                        } else {
                            match f.profile.filter(|&i| i < servers.len()) {
                                Some(i) => servers[i] = server,
                                None => {
                                    servers.insert(0, server);
                                    servers.truncate(MAX_SERVERS);
                                    f.profile = Some(0);
                                }
                            }
                            f.error = None;
                            persist(&mut saved, &servers);
                        }
                    }
                }
                Action::DeleteProfile(i) => {
                    if i < servers.len() {
                        let gone = servers.remove(i);
                        if !servers.iter().any(|s| s.host == gone.host) {
                            mic.forget(&gone.host);
                        }
                        if let Some(path) = vault_path.as_deref() {
                            if let Err(e) = Vault::load(path).forget(&gone.host, &gone.user) {
                                warn!("forgetting the password: {e:#}");
                            }
                            vault_list.retain(|k| !(k.0 == gone.host && k.1 == gone.user));
                        }
                        if let Some(f) = form.as_mut() {
                            f.profile = None;
                        }
                        persist(&mut saved, &servers);
                    }
                }
                Action::ShowPassword(on) => {
                    if let Some(f) = form.as_mut() {
                        f.show_password = on;
                    }
                }
                Action::Option(o, v) => {
                    if let Some(f) = form.as_mut() {
                        let opts = &mut f.options;
                        match o {
                            Opt::Separate => opts.separate = v,
                            Opt::Dual => opts.dual = v,
                            Opt::Audio => opts.audio = v,
                            Opt::Mic => opts.mic = v,
                            Opt::SavePassword => opts.save_password = v,
                        }
                    }
                }
                Action::Layout(i) => {
                    if let Some(&(_, layout, variant)) = LAYOUTS.get(i) {
                        let l = KeyboardLayout { model: args.keyboard_model.clone(), layout: layout.into(),
                            variant: variant.into(), options: args.keyboard_options.clone() };
                        match hid.as_ref().map(|h| h.set_layout(l)) {
                            Some(Err(e)) => warn!("keyboard layout: {e:#}"),
                            _ => {
                                args.keyboard_layout = layout.into();
                                args.keyboard_variant = variant.into();
                            }
                        }
                    }
                }
                Action::CursorScale(c) => cursor_scale = c,
                Action::Curve(c) => {
                    arrangement.curve = crate::steamvr::curve(c);
                    args.curve = arrangement.curve;
                }
                Action::StatsPanel(on) => {
                    stats_on = on;
                    stats_dirty = true;
                }
                Action::DebugLog(on) => {
                    let filter = if on { crate::DEBUG_LOG_FILTER } else { "info" };
                    if crate::set_log_filter(filter) {
                        info!("log filter: {filter}");
                        log_choice = Some(on);
                    } else {
                        warn!("could not change the log filter to {filter}");
                    }
                }
                Action::FullCanvasCopy(on) => {
                    info!("picture copy: {}", if on { "whole canvas" } else { "changed tiles" });
                    args.full_canvas_copy = on;
                    if let Some(c) = converter.as_mut() {
                        c.partial = !on;
                    }
                }
                Action::SmearAfterLoss(on) => {
                    info!("after a loss: {}", if on { "smear" } else { "freeze" });
                    args.smear_after_loss = on;
                    // The operating point is shared by both displays' sessions and read at each loss.
                    for l in feeds.iter().filter_map(Feed::live_ref) {
                        l.cfg.op.lock().after_loss = after_loss(on);
                    }
                }
                Action::Measure(on) => {
                    info!("measurements {}", if on { "on" } else { "off" });
                    args.measure = on;
                    if !on {
                        // The file closes; a new one (appended) when measurements are on again.
                        frame_stats = None;
                    }
                }
                Action::MacFps30(on) => {
                    info!("Mac frame rate: {}; connecting again", if on { 30 } else { 60 });
                    args.mac_fps_30 = on;
                    // pippin changes the frame rate only with a new offer, which a running session cannot
                    // send from here: a new session does it.
                    for l in feeds.iter_mut().filter_map(Feed::live_mut) {
                        l.cfg.op.lock().fps = mac_fps(on);
                        l.restart();
                    }
                }
                Action::ScrollSpeed(f) => {
                    scroll_factor = f;
                    pointer.set_scroll_speed(args.scroll_speed * f);
                }
                Action::ScrollReverse(r) => scroll_reverse = r,
                Action::DisconnectMac(i) if i >= feeds.len() => {}
                Action::DisconnectMac(i) if feeds.len() > 1 => {
                    info!("disconnecting Mac {}", i + 1);
                    drop_feeds(&mut feeds, &[i]);
                    after_removal(&mut router, &mut held_keys, &mut cursor_shapes, &mut mac_layout, &mut converter);
                    if i == 0 {
                        set_primary(&mut args, &feeds);
                    }
                }
                Action::Disconnect | Action::DisconnectMac(_) => {
                    if feeds.iter().any(Feed::is_live) {
                        info!("disconnected");
                        let all: Vec<usize> = (0..feeds.len()).collect();
                        drop_feeds(&mut feeds, &all);
                        after_removal(&mut router, &mut held_keys, &mut cursor_shapes, &mut mac_layout,
                            &mut converter);
                        // A page that was adding a Mac: its secrets go before the new page.
                        if let Some(mut old) = form.take() {
                            wipe(&mut old.password);
                            wipe(&mut old.pin);
                        }
                        pending_save = None;
                        unlock = None;
                        form = Some(ConnectForm::new(&args, displays_per_mac == 2, resolution,
                            None));
                        from_page = true;
                    }
                }
                Action::AddMac => {
                    let live = feeds.iter().filter(|f| f.is_live()).count();
                    if can_add_mac(feeds.len(), live, feeds.iter().any(|f| f.session().is_some()), form.is_some()) {
                        info!("adding a Mac");
                        let mut f = ConnectForm::new(&args, displays_per_mac == 2, resolution,
                            None);
                        // Mac 1 is in the session already: the host is for the new Mac.
                        f.host.clear();
                        f.focus = Field::Host;
                        f.adding = true;
                        form = Some(f);
                        menu_open = true;
                    }
                }
                Action::CancelAdd => {
                    if form.as_ref().is_some_and(|f| f.adding) {
                        info!("adding a Mac cancelled");
                        if let Some(mut f) = form.take() {
                            wipe(&mut f.password);
                            wipe(&mut f.pin);
                        }
                        pending_save = None;
                        unlock = None;
                        // A Mac that is still connecting for this page goes too.
                        let gone: Vec<usize> = feeds.iter().enumerate()
                            .filter(|(_, f)| f.live_ref().is_some_and(|l| l.from_form)).map(|(i, _)| i).collect();
                        if !gone.is_empty() {
                            drop_feeds(&mut feeds, &gone);
                            after_removal(&mut router, &mut held_keys, &mut cursor_shapes, &mut mac_layout,
                                &mut converter);
                        }
                    }
                }
                Action::Dual(on) => {
                    displays_per_mac = if on { 2 } else { 1 };
                    if converter.is_none() {
                        sizes.switch(&mut arrangement, displays_per_mac);
                    } // else: the panels follow the canvas when the new pictures come
                    new_pixels = true;
                    update_active(&mut servers, &mut saved, &args, |sv| sv.dual = on);
                }
                Action::ResolutionOption(r) => {
                    if let Some(f) = form.as_mut() {
                        f.options.resolution = r;
                    }
                }
                Action::Resolution(r) => {
                    resolution = r;
                    new_pixels = true;
                    update_active(&mut servers, &mut saved, &args, |sv| sv.resolution = r);
                }
                Action::Width(w) => {
                    arrangement.width_m = w * arrangement.panels as f32;
                }
                Action::Distance(d) => arrangement.distance_m = d,
                Action::Height(h) => arrangement.height_m = h,
                Action::SideAngle(a) if form.is_some() => {
                    if let Some(f) = form.as_mut() {
                        f.options.side_angle_deg = a.map(|d| d.clamp(0.0, Arrangement::MAX_SIDE_ANGLE_DEG));
                    }
                }
                Action::SideAngle(a) => {
                    arrangement.side_angle_deg = a.map(|d| d.clamp(0.0, Arrangement::MAX_SIDE_ANGLE_DEG));
                    args.side_angle_deg = arrangement.side_angle_deg;
                    let angle = arrangement.side_angle_deg;
                    update_active(&mut servers, &mut saved, &args, |sv| sv.side_angle_deg = angle);
                }
                Action::Recentre => {
                    menu_place = None;
                    if let Some(head) = &last_head {
                        let h: &screenpane_input::Ray = head;
                        let f = h.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
                        arrangement.yaw = (-f.x).atan2(-f.z);
                        arrangement.height_m = h.position.y;
                    }
                }
                Action::Mic(on) => {
                    mic.switch(on);
                    update_active(&mut servers, &mut saved, &args, |sv| sv.mic = on);
                }
                Action::MicPair => {
                    if let Some(h) = &mic_host {
                        mic.pair(h);
                    }
                }
                Action::MicCancel => mic.cancel(),
                Action::MicConfirm => mic.confirm(),
                Action::MicUnlock => {
                    if let Some(h) = &mic_host {
                        mic.unlock_typed(h);
                    }
                }
                Action::MicForget => {
                    if let Some(h) = &mic_host {
                        mic.forget(h);
                    }
                }
                Action::MicFocus(f) => mic.focus(f),
                Action::Close => menu_open = form.is_some(),
                Action::Quit => STOP.store(true, Ordering::Relaxed),
            }
        }
        // Connect from the Connect page, with its options.
        if connect_requested && let Some(f) = form.as_ref().filter(|f| !f.busy) {
            let o = f.options;
            let adding = f.adding;
            if !adding {
                // An added Mac gets the session's current options (screens, sound: they are for the
                // whole session), so the page's options are not applied.
                args.session.kind = if o.separate { crate::SessionKind::Separate } else { crate::SessionKind::Share };
                args.session.audio = if o.audio { crate::Toggle::On } else { crate::Toggle::Off };
                arrangement.side_angle_deg = o.side_angle_deg;
                args.side_angle_deg = o.side_angle_deg;
                mic.switch(o.mic);
                displays_per_mac = if o.dual { 2 } else { 1 };
                sizes.switch(&mut arrangement, displays_per_mac);
                resolution = o.resolution;
            }
            let want = wanted_display(displays_per_mac, resolution);
            let f = form.as_mut().expect("form");
            let key = (f.host.trim().to_owned(), f.user.trim().to_owned());
            if f.password.is_empty() && vault_list.contains(&key) {
                // A saved password: open it with the PIN, off the XR thread (Argon2id is slow on purpose).
                match (vault_path.clone(), f.pin.is_empty()) {
                    (_, true) => f.error = Some("Type the PIN.".into()),
                    (None, _) => f.error = Some("Saved passwords need the settings file.".into()),
                    (Some(path), false) => {
                        let pin = Zeroizing::new(std::mem::take(&mut f.pin));
                        if !adding {
                            mic.unlock_with(&key.0, &pin);
                        }
                        let (tx, rx) = crossbeam_channel::bounded(1);
                        std::thread::spawn(move || {
                            let _ = tx.send(Vault::load(&path).open(&key.0, &key.1, &pin));
                        });
                        f.busy = true;
                        f.error = None;
                        unlock = Some((rx, want));
                    }
                }
            } else {
                let save = f.options.save_password && !f.password.is_empty();
                if save && f.pin.chars().count() < MIN_PIN {
                    f.error = Some(format!("Type a PIN of at least {MIN_PIN} characters, or set Save password to No."));
                } else {
                    pending_save = save.then(|| (key.0.clone(), key.1.clone(), Zeroizing::new(f.pin.clone()),
                        Zeroizing::new(f.password.clone())));
                    if !adding {
                        mic.unlock_with(&key.0, &f.pin);
                    }
                    connect_now(&mut form, &mut feeds, &args, want, displays_per_mac);
                    // connect_now sets `busy` when a session started.
                    if form.as_ref().is_some_and(|f| f.busy) {
                        if !adding {
                            asked = (want, displays_per_mac);
                        }
                        from_page = true;
                    } else {
                        pending_save = None;
                    }
                }
            }
        }
        // A saved password was opened with the PIN (or not).
        if let Some((rx, want)) = &unlock
            && let Ok(result) = rx.try_recv()
        {
            let want = *want;
            unlock = None;
            let adding = form.as_ref().is_some_and(|f| f.adding);
            if let Some(f) = form.as_mut() {
                f.busy = false;
                match result {
                    Ok(pw) => {
                        f.password = String::clone(&pw);
                        connect_now(&mut form, &mut feeds, &args, want, displays_per_mac);
                        if form.as_ref().is_some_and(|f| f.busy) {
                            if !adding {
                                asked = (want, displays_per_mac);
                            }
                            from_page = true;
                        }
                    }
                    Err(e) => f.error = Some(format!("{e:#}")),
                }
            }
        }
        // A new layout or resolution: ask the Mac for the matching display size now.
        if new_pixels {
            let want = (wanted_display(displays_per_mac, resolution), displays_per_mac);
            if want != asked && ask_all(&mut feeds, want.0, want.1) {
                asked = want;
            }
        }
        let frame_input = FrameInput {
            menu: menu_open.then(|| menu_place.unwrap_or_else(|| menu_panel(&arrangement))),
            stats: (stats_on && stats_view.is_some()).then(|| stats_panel(stats_place.get_or_insert_with(||
                stats_layout(&arrangement)))),
            keyboard: (keyboard_on && keyboard_view.is_some()).then(|| keyboard_panel(keyboard_place
                .get_or_insert_with(|| keyboard_layout(&arrangement)))),
            panels: screen.as_ref().map(|s| s.panels.clone()).unwrap_or_default(),
            cursor,
            cursor_m: if menu_cursor.is_some() { 0.008 } else { 0.006 * cursor_scale * arrangement.distance_m / 1.5 },
            force: args.always_draw,
        };

        let has_new = feeds.iter().any(|f| f.pending.iter().any(Option::is_some));
        let info = match converter.as_mut() {
            Some(conv) if has_new && !screens_hidden => {
                let feeds = &mut feeds;
                let spans = mac_layout.as_ref().map(|l| l.spans.as_slice()).unwrap_or(&[]);
                let tm = &mut timings;
                tm.measure = args.measure;
                xr.frame(&frame_input, Some(&mut |images| {
                    let (t0, cpu0) = (Instant::now(), if tm.measure { thread_cpu_ms() } else { 0.0 });
                    // The previous frame's GPU work: normally done long ago (a whole frame of time).
                    conv.wait_idle()?;
                    if let Some(ms) = conv.take_gpu_ms() {
                        tm.gpu.push(ms);
                    }
                    let t1 = Instant::now();
                    for (fi, feed) in feeds.iter_mut().enumerate() {
                        // The feed's tile numbers are local: its first tile is `tile_base` on the canvas.
                        let tile_base = spans.get(fi).map_or(0, |s| s.tile_base);
                        for (tile, slot) in feed.pending.iter_mut().enumerate() {
                            if let Some(pic) = slot.take() {
                                let planes = [0, 1, 2].map(|i| {
                                    let p = pic.plane(i);
                                    PlaneData { data: p.data, stride: p.stride as usize, width: p.width,
                                        height: p.height }
                                });
                                // A picture of another size (the Mac changed a display's mode): skipped; the
                                // layout follows the new pictures on the next frame.
                                if let Err(e) = conv.put_tile((tile_base + tile) as u32, planes) {
                                    tracing::warn!("{e:#}");
                                }
                            }
                        }
                    }
                    let t2 = Instant::now();
                    let changed = conv.submit_columns(images, screenpane_openvr::SCREEN_IMAGE_LAYOUT)?;
                    let ms = |a: Instant, b: Instant| b.duration_since(a).as_secs_f32() * 1000.0;
                    let end = Instant::now();
                    tm.draw.push(ms(t0, end));
                    if tm.measure {
                        tm.draw_cpu.push(thread_cpu_ms() - cpu0);
                    }
                    tm.wait.push(ms(t0, t1));
                    tm.copy.push(ms(t1, t2));
                    tm.submit.push(ms(t2, end));
                    Ok(changed)
                }))?
            }
            _ => xr.frame(&frame_input, None)?,
        };
        last_dt = info.dt;
        last_head = info.head;
        let pressed_menu = info.hands.iter().any(|h| h.menu);
        if pressed_menu && !menu_button {
            menu_open = !menu_open;
            info!("menu {}", if menu_open { "open" } else { "closed" });
        }
        menu_button = pressed_menu;
        // Not on the Connect page: it has its own keyboard.
        let pressed_keyboard = info.hands.iter().any(|h| h.keyboard);
        keyboard_pressed = pressed_keyboard && !keyboard_button && form.is_none() && screen.is_some();
        keyboard_button = pressed_keyboard;
        // The move bar under the menu (as in SteamVR): while the trigger pressed on it is held, the menu follows the
        // ray at the same distance from the hand, facing the head. Recentre puts it back below the screens.
        if !menu_moving || !menu_open {
            menu_grab = None;
        } else if let Some(ray) = menu_hand.and_then(|i| info.hands[i].ray) {
            let now = menu_place.unwrap_or_else(|| menu_panel(&arrangement));
            let grab = *menu_grab.get_or_insert_with(|| {
                let bar = (0.5, 1.0 - screenpane_ui::MOVE_STRIP * 1.5 / 2.0 / MENU_PX.1 as f32);
                let (pt, uv) = Surface { panels: vec![now], canvas: MENU_PX }.hit_point(&ray)
                    .map_or((now.point(bar, 0.0), bar), |(pt, _, uv)| (pt, uv));
                let (dx, dy, dz) = (pt.x - ray.position.x, pt.y - ray.position.y, pt.z - ray.position.z);
                info!("menu: moving");
                ((dx * dx + dy * dy + dz * dz).sqrt(), uv)
            });
            let head = info.head.map_or(Vec3::default(), |h| h.position);
            menu_place = Some(dragged_menu(&now, &ray, head, grab.0, grab.1));
        }
        // The ray on the menu: it gets the pointer (right hand first), and the Mac does not. A press that started
        // on the menu stays with the menu until it is released.
        let menu_surface = Surface { panels: vec![menu_place.unwrap_or_else(|| menu_panel(&arrangement))],
            canvas: MENU_PX };
        if menu_ptr_buttons == 0 {
            menu_hand = menu_open.then(|| [1, 0].into_iter()
                .find(|&i| info.hands[i].ray.is_some_and(|r| menu_surface.hit(&r).is_some()))).flatten();
        }
        let on_menu = menu_hand.map(|i| (i, info.hands[i]));
        match on_menu {
            Some((_, hand)) => {
                for ev in menu_ptr.update(&menu_surface, &hand, info.dt) {
                    menu_ptr_at = Some((ev.x, ev.y));
                    menu_ptr_buttons = ev.buttons & screenpane_input::BTN_LEFT;
                }
                menu_pointer = menu_ptr_at.map(|(x, y)| (x as f32 / MENU_PX.0 as f32, y as f32 / MENU_PX.1 as f32));
                menu_pressed = menu_ptr_buttons != 0;
            }
            None => {
                (menu_pointer, menu_pressed) = (None, false);
                menu_ptr = Pointer::new(pointer_config);
                (menu_ptr_at, menu_ptr_buttons) = (None, 0);
            }
        }
        // The ray on the keyboard panel (not while the menu has it): the keys get the pointer, the Mac does not.
        let keyboard_shown = keyboard_on && keyboard_view.is_some();
        let kb_surface = keyboard_place.as_ref()
            .map(|p| Surface { panels: vec![keyboard_panel(p)], canvas: KEYBOARD_PX });
        if kb_ptr_buttons == 0 {
            kb_hand = kb_surface.as_ref().filter(|_| keyboard_shown && on_menu.is_none()
                && keyboard_mover.grabbing().is_none()).and_then(|ks| [1, 0].into_iter()
                .find(|&i| info.hands[i].ray.is_some_and(|r| ks.hit(&r).is_some())));
        }
        let on_keyboard = kb_hand.map(|i| (i, info.hands[i]));
        match (on_keyboard, kb_surface.as_ref()) {
            (Some((_, hand)), Some(ks)) => {
                for ev in kb_ptr.update(ks, &hand, info.dt) {
                    kb_ptr_at = Some((ev.x, ev.y));
                    kb_ptr_buttons = ev.buttons & screenpane_input::BTN_LEFT;
                }
                kb_pointer = kb_ptr_at.map(|(x, y)| (x as f32 / KEYBOARD_PX.0 as f32, y as f32 / KEYBOARD_PX.1 as f32));
                kb_pressed = kb_ptr_buttons != 0;
            }
            _ => {
                (kb_pointer, kb_pressed) = (None, false);
                kb_ptr = Pointer::new(pointer_config);
                (kb_ptr_at, kb_ptr_buttons) = (None, 0);
            }
        }
        // The keyboard panel moves with the grip like a screen (stick click: back below the screens).
        if let Some(place) = keyboard_place.as_mut().filter(|_| keyboard_shown && mover.grabbing().is_none()
            && stats_mover.grabbing().is_none())
        {
            let surface = Surface { panels: vec![keyboard_panel(place)], canvas: KEYBOARD_PX };
            let reset = keyboard_mover.grabbing().is_some_and(|h| info.hands[h].stick_click);
            keyboard_mover.update(place, &surface, &info.hands, None, info.dt);
            if reset {
                *place = keyboard_layout(&arrangement);
            }
        }
        // The stats panel moves with the grip like a screen; it comes first, as it is in front of the screens.
        let stats_shown = stats_on && stats_view.is_some();
        if let Some(place) = stats_place.as_mut().filter(|_| stats_shown && mover.grabbing().is_none()
            && keyboard_mover.grabbing().is_none())
        {
            let surface = place.surface(STATS_PX);
            // A stick click on it puts it back next to the screens.
            let reset = stats_mover.grabbing().is_some_and(|h| info.hands[h].stick_click);
            stats_mover.update(place, &surface, &info.hands, None, info.dt);
            if reset {
                *place = stats_layout(&arrangement);
            }
        }
        if let Some(s) = screen.as_ref().filter(|_| stats_mover.grabbing().is_none()
            && keyboard_mover.grabbing().is_none())
        {
            last_hands = info.hands;
            let (before, held) = (arrangement, mover.grabbing());
            if mover.update(&mut arrangement, s, &info.hands, info.head.as_ref(), info.dt)
                && arrangement.width_m != before.width_m
            {
            }
            if mover.grabbing() != held {
                info!("screens {} (width {:.2} m, distance {:.2} m)", if held.is_none() { "grabbed" } else { "let go" },
                    arrangement.width_m, arrangement.distance_m);
            }
        }
        // Pointer: the right hand when it points at the screen, else the left one; none while a screen is held.
        if let Some(s) = screen.as_ref().filter(|_| mover.grabbing().is_none() && stats_mover.grabbing().is_none()
            && keyboard_mover.grabbing().is_none() && on_menu.is_none() && on_keyboard.is_none())
        {
            let active = if info.hands[1].ray.is_some_and(|r| s.hit(&r).is_some()) { 1 } else { 0 };
            let mut hand = info.hands[active];
            if scroll_reverse {
                hand.scroll = -hand.scroll;
            }
            let spans = mac_layout.as_ref().map(|l| l.spans.as_slice()).unwrap_or(&[]);
            for mut ev in pointer.update(s, &hand, info.dt) {
                ev.buttons |= mouse.buttons();
                mouse.follow((ev.x, ev.y));
                last_pos = Some((ev.x, ev.y));
                pointer_events += 1;
                send_pointer(&feeds, &mut router, spans, &mut routed_to, &ev);
            }
        }
        if let (Some(path), Some(conv)) = (args.snapshot.as_ref(), converter.as_ref())
            && !snapshot_done && info.drew && start.elapsed() >= Duration::from_secs(args.snapshot_after)
        {
            snapshot_done = true;
            match conv.read_rgba().and_then(|rgba| write_ppm(path, conv.layout(), &rgba)) {
                Ok(()) => info!("snapshot saved to {}", path.display()),
                Err(e) => warn!("snapshot: {e:#}"),
            }
        }
        if (pointer_events > 0 || keys_sent > 0) && second.elapsed() >= Duration::from_millis(999) {
            // Counts only: key events can be passwords.
            info!("pointer events {pointer_events}, key events {keys_sent}");
            pointer_events = 0;
            keys_sent = 0;
        }
        frames += 1;
        wanted += info.should_render as u32;
        drawn += info.drew as u32;
        timings.measure = args.measure;
        timings.frame(&info.times);
        if let Some(sec) = log_second(&mut second, &feeds, &times, &mut frames, &mut wanted, &mut drawn,
            &mut timings)
        {
            let (pictures_min, gpu) = (sec.pictures_min, sec.gpu_ms);
            // One stats sample per second: pippin's line (if new), CPU, and our own counts.
            // Each Mac has its own sample, from its own files; this one is the Frame's.
            for feed in &mut feeds {
                let mut mac_sample = Sample::unknown();
                if let Some(line) = feed.stats.file.as_mut().and_then(StatsFile::newest) {
                    parse_line(&line, &mut mac_sample);
                }
                if let Some(line) = feed.stats.file2.as_mut().and_then(StatsFile::newest) {
                    let mut d2 = Sample::unknown();
                    if parse_line(&line, &mut d2) {
                        mac_sample.set_display2(&d2);
                    }
                }
                feed.stats.history.push(mac_sample);
            }
            let mut sample = Sample::unknown();
            let live = feeds.iter().any(Feed::is_live);
            if live && !args.decode_on_all_cores {
                crate::free_receive_threads(&mut seen_threads);
            }
            if wifi.is_none() && (stats_on || (live && args.measure) || tracing::enabled!(tracing::Level::DEBUG)) {
                wifi = Some(WifiWatch::start());
            }
            // Is the stream on Wi-Fi at all? With the Mac on the USB cable, Wi-Fi numbers are not the stream's.
            // (Mac 1 only: the link numbers are the Frame's, one Wi-Fi link for both Macs.)
            if let Some(l) = feeds.first().and_then(Feed::live_ref) {
                let host = l.cfg.host;
                if route.is_none_or(|(h, at, _)| h != host || at.elapsed() >= Duration::from_secs(10)) {
                    let by_wifi = crate::netstats::reached_by_wifi(host).unwrap_or(true);
                    if route.is_none_or(|(h, _, w)| h != host || w != by_wifi) {
                        info!("the Mac ({host}) is reached by {}", if by_wifi { "Wi-Fi" } else { "a wired link" });
                    }
                    route = Some((host, Instant::now(), by_wifi));
                }
            }
            history.wired = route.is_some_and(|r| !r.2);
            let link = wifi.as_ref().and_then(WifiWatch::latest);
            if let Some(w) = &link {
                (sample.wifi_dbm, sample.wifi_rx_mbit) = (w.signal_dbm, w.rx_mbit);
                // Every 30 s in the log: the link explains loss the Frame does not see (it drops nothing itself).
                if wifi_logged.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
                    wifi_logged = Some(Instant::now());
                    info!("Wi-Fi {}: {} ({} MHz), signal {} dBm, receive {} Mbit/s ({}), send {} Mbit/s; \
                        since connected: rx drop misc {}, beacon loss {}, tx retries {}, tx failed {}", w.interface,
                        w.band(), w.freq_mhz, w.signal_dbm, w.rx_mbit, w.rx_detail, w.tx_mbit, w.rx_drop_misc,
                        w.beacon_loss, w.tx_retries, w.tx_failed);
                }
            }
            let udp = std::fs::read_to_string("/proc/net/snmp").ok().and_then(|t| udp_rcvbuf_errors(&t));
            (sample.wifi_drops_ps, sample.udp_drops_ps) = drop_rates.sample(link.as_ref().map(|w| w.rx_drop_misc), udp);
            (sample.cpu_total, sample.cpu_fast_max, sample.cpu_self) = cpu.sample();
            sample.pictures_min = pictures_min;
            sample.gpu_ms = gpu;
            history.push(sample);
            if live && args.measure && frame_stats.is_none()
                && let Some(p) = &args.stats_json
            {
                let path = frame_stats_path(p);
                match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                    Ok(f) => {
                        info!("writing the Frame's numbers to {}", path.display());
                        frame_stats = Some(f);
                    }
                    Err(e) => warn!("{}: {e}", path.display()),
                }
            }
            if let Some(f) = frame_stats.as_mut() {
                let rx_pps = match (link.as_ref().map(|w| w.rx_packets), rx_packets) {
                    (Some(n), Some((last, at))) if n >= last => (n - last) as f32 / at.elapsed().as_secs_f32().max(1e-3),
                    _ => f32::NAN,
                };
                rx_packets = link.as_ref().map(|w| (w.rx_packets, Instant::now()));
                let line = frame_line(&sec, &sample, link.as_ref(), rx_pps, &crate::netstats::Power::read());
                use std::io::Write;
                if let Err(e) = writeln!(f, "{line}") {
                    warn!("Frame stats: {e}");
                    frame_stats = None;
                }
            }
            stats_dirty = true;
        }
        // The stats panel: redrawn once per second.
        if stats_on && stats_dirty {
            stats_dirty = false;
            if stats_view.is_none() {
                match xr.ensure_panel(UiPanel::Stats, STATS_PX.0, STATS_PX.1).and_then(|(images, format, srgb)|
                    MenuRenderer::new(xr.vk(), format, srgb, STATS_PX, &images))
                {
                    Ok(r) => stats_view = Some((StatsView::new(STATS_PX, 1.5), r)),
                    Err(e) => {
                        warn!("stats panel: {e:#}");
                        stats_on = false;
                    }
                }
            }
            if let Some((v, r)) = stats_view.as_mut() {
                let canvas = converter.as_ref().map(|c| c.layout());
                let mut summary = vec![match canvas {
                    Some(l) => format!("Canvas {}x{} in {} tiles; asked for {} display(s) of {}x{} points", l.canvas_width(), l.height(),
                        l.tiles(), asked.1, asked.0.width, asked.0.height),
                    None => "No picture yet".to_owned(),
                }];
                if let Some(w) = wifi.as_ref().and_then(WifiWatch::latest) {
                    summary.push(format!("Wi-Fi: {} ({:.0} MHz), signal {:.0} dBm, receive {:.0} Mbit/s ({})", w.band(),
                        w.freq_mhz, w.signal_dbm, w.rx_mbit, w.rx_detail));
                }
                // The Macs with a session file (not the test clips), one chart line each.
                let macs: Vec<(&History, String)> = feeds.iter().filter(|f| f.stats.slot.is_some())
                    .map(|f| (&f.stats.history, f.live_ref().map_or_else(String::new, |l| mac_name(&servers, &l.host))))
                    .collect();
                if macs.len() > 1 {
                    for (n, (h, name)) in macs.iter().enumerate() {
                        let last = |f: fn(&Sample) -> f32| h.samples.back().map_or(f32::NAN, f);
                        let mbps = last(|s| s.mbps) + last(|s| s.mbps2).max(0.0);
                        summary.push(format!("{} ({name}): {} pictures/s, {} Mb/s",
                            crate::netstats::MAC_LABELS.get(n).copied().unwrap_or("Mac"),
                            last_text(last(|s| s.presented_fps)), last_text(mbps)));
                    }
                }
                let hs: Vec<&History> = macs.iter().map(|m| m.0).collect();
                let mut f = v.frame("Stats (last minute)", &summary, &History::charts_multi(&history, &hs), 1.0);
                if let Err(e) = xr.draw_panel(UiPanel::Stats, &mut |i| r.draw(i, &f.primitives, &mut f.textures_delta,
                    f.pixels_per_point))
                {
                    warn!("stats panel: {e:#}");
                }
                f.discard();
            }
        }
    }

    if let Some((path, mut s)) = saved {
        sizes.keep(&arrangement);
        s.set("width_m", format!("{:.3}", sizes.single.0));
        s.set("distance_m", format!("{:.3}", sizes.single.1));
        s.set("dual_width_m", format!("{:.3}", sizes.dual.0));
        s.set("dual_distance_m", format!("{:.3}", sizes.dual.1));
        s.set("height_m", format!("{:.3}", arrangement.height_m));
        s.set("cursor_scale", format!("{cursor_scale:.3}"));
        s.set("curve", format!("{:.2}", arrangement.curve));
        s.set("scroll_speed", format!("{:.2}", args.scroll_speed * scroll_factor));
        s.set("wheel_clicks", wheel_clicks(args.wheel_clicks, scroll_factor));
        s.set("reverse_scroll", scroll_reverse);
        s.set("stats_panel", stats_on);
        s.set("keyboard_panel", keyboard_on);
        s.set("mic", mic.enabled);
        s.set("full_canvas_copy", args.full_canvas_copy);
        s.set("smear_after_loss", args.smear_after_loss);
        s.set("measure", args.measure);
        s.set("mac_fps_30", args.mac_fps_30);
        s.set("side_angle_deg", args.side_angle_deg.map_or("arc".to_owned(), |d| format!("{d:.0}")));
        // The log filter only when chosen in the menu (a filter typed with --log or written by hand stays).
        if let Some(on) = log_choice {
            s.set("log", if on { crate::DEBUG_LOG_FILTER } else { "" });
        }
        s.set_servers(&servers);
        s.set("layout", value_name(if displays_per_mac == 2 { LayoutKind::Dual } else { LayoutKind::Single }));
        s.set("resolution", resolution);
        s.set("keyboard_layout", &args.keyboard_layout);
        s.set("keyboard_variant", &args.keyboard_variant);
        if feeds.iter().any(Feed::is_live) {
            if let Some(h) = &args.host {
                s.set("host", h);
            }
            if let Some(u) = &args.user {
                s.set("user", u);
            }
        }
        match s.save(&path) {
            Ok(()) => info!("settings saved to {}", path.display()),
            Err(e) => warn!("settings: {e:#}"),
        }
    }
    drop(menu);
    drop(stats_view);
    drop(keyboard_view);
    drop(converter);
    for feed in feeds {
        if let Source::Live(live) = feed.source
            && let Some(s) = live.session
        {
            s.shutdown();
        }
    }
    if own_stats && let Some(p) = &args.stats_json {
        let _ = std::fs::remove_file(frame_stats_path(p));
        for slot in 1..=MAX_MACS {
            let p = stats_path(p, slot);
            let _ = std::fs::remove_file(display2_path(&p));
            let _ = std::fs::remove_file(p);
        }
    }
    info!("done after {:.1} s", start.elapsed().as_secs_f32());
    Ok(())
}

/// A value for a summary line: rounded, or "-" when unknown.
fn last_text(v: f32) -> String {
    if v.is_finite() { format!("{v:.0}") } else { "-".into() }
}

/// Where the Frame's own numbers go: `<stem>-frame<ext>` next to Mac 1's metrics file `path`.
fn frame_stats_path(path: &std::path::Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!("{stem}-frame{ext}"))
}

/// One JSON line of the Frame's numbers. `t` is Unix time in seconds, like pippin's lines. Unknown values are
/// null.
fn frame_line(sec: &Second, s: &Sample, wifi: Option<&crate::netstats::Wifi>, rx_pps: f32,
    power: &crate::netstats::Power) -> String {
    let n = |v: f32| if v.is_finite() { serde_json::json!((v * 100.0).round() / 100.0) } else { serde_json::Value::Null };
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    serde_json::json!({
        "t": (t * 1000.0).round() / 1000.0,
        "xr_frames": sec.frames, "drawn": sec.drawn, "textures": sec.textures,
        "work_p50_ms": n(sec.work_p50), "work_p95_ms": n(sec.work_p95), "work_max_ms": n(sec.work_max),
        "gpu_p50_ms": n(sec.gpu_ms), "pictures_min": n(sec.pictures_min),
        "cpu_total": n(s.cpu_total), "cpu_fast_max": n(s.cpu_fast_max), "cpu_self": n(s.cpu_self),
        "wifi_dbm": n(s.wifi_dbm), "wifi_rx_mbit": n(s.wifi_rx_mbit), "wifi_rx_pps": n(rx_pps),
        "wifi_drops_ps": n(s.wifi_drops_ps), "udp_drops_ps": n(s.udp_drops_ps),
        "beacon_loss": wifi.map(|w| w.beacon_loss), "tx_retries": wifi.map(|w| w.tx_retries),
        "tx_failed": wifi.map(|w| w.tx_failed),
        "power_w": n(power.total_w()), "battery_w": n(power.battery_w), "usb_limit_w": n(power.usb_w),
        "battery_pct": n(power.battery_pct),
    }).to_string()
}

/// Where pippin writes display 2's metrics: `<stem>-display2<ext>` next to `path`.
fn display2_path(path: &std::path::Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!("{stem}-display2{ext}"))
}

/// Writes RGBA bytes as a binary PPM (RGB) image.
fn write_ppm(path: &std::path::Path, l: CanvasLayout, rgba: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(f, "P6\n{} {}\n255\n", l.canvas_width(), l.height())?;
    for px in rgba.as_chunks::<4>().0 {
        f.write_all(&px[..3])?;
    }
    Ok(())
}

/// Where the frame time went, collected for the once-a-second log line.
#[derive(Default)]
struct Timings {
    /// The draw callback (convert and submit), per drawn frame: wall time, and the render thread's CPU time
    /// (less than the wall time when the thread waited or lost its core).
    draw: Vec<f32>,
    draw_cpu: Vec<f32>,
    /// Parts of the draw: waiting for the previous convert, copying the planes, recording and submitting.
    wait: Vec<f32>,
    copy: Vec<f32>,
    submit: Vec<f32>,
    /// GPU time of the convert, per drawn frame.
    gpu: Vec<f32>,
    /// One loop without the wait for the frame sync: all our work in a frame. Over ~11 ms, the loop misses a
    /// 90 Hz frame. `work_cpu`: the render thread's CPU time in the same loop (wall minus CPU = waits, or time
    /// without a core).
    work: Vec<f32>,
    work_cpu: Vec<f32>,
    last_cpu: f32,
    /// The wait for the frame sync.
    sync: Vec<f32>,
    /// `SetOverlayTexture` for the screens, per call batch, and the number of calls.
    texture: Vec<f32>,
    textures: u32,
    /// Placing overlays and reading controllers.
    place: Vec<f32>,
    last: Option<Instant>,
    /// Measurements are on (`--measure`): the CPU times are read (a system call each) and the line is logged.
    measure: bool,
}

impl Timings {
    /// Counts one frame (call once per loop, after `Xr::frame`).
    fn frame(&mut self, t: &screenpane_openvr::FrameTimes) {
        let now = Instant::now();
        let cpu = if self.measure { thread_cpu_ms() } else { 0.0 };
        if let Some(last) = self.last {
            self.work.push((now.duration_since(last).as_secs_f32() * 1000.0 - t.sync_ms).max(0.0));
            self.work_cpu.push(cpu - self.last_cpu);
        }
        self.last = Some(now);
        self.last_cpu = cpu;
        self.sync.push(t.sync_ms);
        self.place.push(t.place_ms);
        if t.textures > 0 {
            self.texture.push(t.texture_ms);
            self.textures += t.textures;
        }
    }

    fn clear(&mut self) {
        let (last, last_cpu, measure) = (self.last, self.last_cpu, self.measure);
        *self = Self { last, last_cpu, measure, ..Default::default() };
    }
}

/// CPU time of the calling thread in milliseconds (0 where unknown).
fn thread_cpu_ms() -> f32 {
    #[cfg(target_os = "linux")]
    unsafe {
        let mut ts = std::mem::zeroed::<libc::timespec>();
        if libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) == 0 {
            return ts.tv_sec as f32 * 1000.0 + ts.tv_nsec as f32 / 1e6;
        }
    }
    0.0
}

/// The value at quantile `q` (0..1) of `v` (sorts it); 0 if empty.
fn quantile(v: &mut [f32], q: f32) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(((v.len() as f32 * q) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0)
}

/// The numbers of the second `log_second` just logged.
struct Second {
    frames: u32,
    drawn: u32,
    textures: u32,
    work_p50: f32,
    work_p95: f32,
    work_max: f32,
    /// Pictures per second of the slowest tile (NaN with no tiles).
    pictures_min: f32,
    gpu_ms: f32,
}

fn log_second(second: &mut Instant, feeds: &[Feed], times: &DecodeTimes, frames: &mut u32, wanted: &mut u32,
    drawn: &mut u32, t: &mut Timings) -> Option<Second> {
    if second.elapsed() < Duration::from_secs(1) {
        return None;
    }
    *second = Instant::now();
    // Pictures per tile: the feeds' tiles one after the other (the order of the canvas tiles).
    let pics: Vec<u32> = feeds.iter().flat_map(|f| f.store.take_counts()).collect();
    let dec: Vec<String> = times.take().iter().map(|s| format!("{:.1}/{:.1}/{:.1}", s.p50, s.p95, s.max)).collect();
    let q = quantile;
    let work_max = t.work.iter().copied().fold(0.0, f32::max);
    if t.measure {
        info!("xr frames {frames} (render {wanted}, drawn {drawn}) | pictures/tile {pics:?} | work ms p50 {:.1} p95 {:.1} \
            max {work_max:.1} (thread cpu p95 {:.1}) | sync wait ms p50 {:.1} | draw ms p50 {:.1} p95 {:.1} (thread cpu \
            p95 {:.1}; gpu wait p95 {:.1}, copy p95 {:.1}, submit p95 {:.1}) | gpu ms p50 {:.1} p95 {:.1} | textures {} \
            ms p50 {:.1} p95 {:.1} | place ms p95 {:.1} | decode ms p50/p95/max per tile [{}]",
            q(&mut t.work, 0.5), q(&mut t.work, 0.95), q(&mut t.work_cpu, 0.95), q(&mut t.sync, 0.5),
            q(&mut t.draw, 0.5), q(&mut t.draw, 0.95), q(&mut t.draw_cpu, 0.95), q(&mut t.wait, 0.95),
            q(&mut t.copy, 0.95), q(&mut t.submit, 0.95), q(&mut t.gpu, 0.5), q(&mut t.gpu, 0.95), t.textures,
            q(&mut t.texture, 0.5), q(&mut t.texture, 0.95), q(&mut t.place, 0.95), dec.join(", "));
    }
    let out = Second { frames: *frames, drawn: *drawn, textures: t.textures, work_p50: q(&mut t.work, 0.5),
        work_p95: q(&mut t.work, 0.95), work_max, pictures_min: pics.iter().copied().min().map_or(f32::NAN, |p| p as f32),
        gpu_ms: q(&mut t.gpu, 0.5) };
    t.clear();
    *frames = 0;
    *wanted = 0;
    *drawn = 0;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_menu_keeps_the_held_point_on_the_ray_and_faces_the_head() {
        let a = Arrangement { yaw: 0.0, height_m: 0.0, distance_m: 1.5, width_m: 1.8, panels: 1, gap_m: 0.0,
            side_angle_deg: None, curve: 0.0 };
        let template = menu_panel(&a);
        // A ray from the right hand, pointing 45 degrees to the left (-Z turned toward -X).
        let half = std::f32::consts::FRAC_PI_8;
        let ray = screenpane_input::Ray { position: Vec3 { x: 0.2, y: -0.3, z: -0.2 },
            orientation: screenpane_input::Quat { x: 0.0, y: half.sin(), z: 0.0, w: half.cos() } };
        let head = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
        let uv = (0.5, 0.97);
        let m = dragged_menu(&template, &ray, head, 0.6, uv);
        let held = m.point(uv, 0.0);
        let d = ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
        let want = Vec3 { x: 0.2 + d.x * 0.6, y: -0.3 + d.y * 0.6, z: -0.2 + d.z * 0.6 };
        assert!((held.x - want.x).abs() < 1e-4 && (held.y - want.y).abs() < 1e-4 && (held.z - want.z).abs() < 1e-4,
            "{held:?} is not {want:?}");
        // It faces the head: the head is in front of the panel's middle, on its normal.
        let n = rotate_y(Vec3 { x: 0.0, y: 0.0, z: 1.0 }, m.yaw);
        let to_head = Vec3 { x: head.x - m.center.x, y: 0.0, z: head.z - m.center.z };
        let len = (to_head.x * to_head.x + to_head.z * to_head.z).sqrt();
        assert!((n.x * to_head.x + n.z * to_head.z) / len > 0.99, "yaw {} does not face the head", m.yaw);
        assert_eq!((m.pitch, m.width_m, m.height_m), (0.0, template.width_m, template.height_m));
    }

    #[test]
    fn keyboard_starts_below_the_screens_leaning_back() {
        let a = Arrangement { yaw: 0.0, height_m: 0.0, distance_m: 1.5, width_m: 1.8, panels: 1, gap_m: 0.0,
            side_angle_deg: None, curve: 0.0 };
        let k = keyboard_panel(&keyboard_layout(&a));
        let screen_bottom = -a.width_m * 9.0 / 16.0 / 2.0;
        assert!(k.pitch > 0.4 && k.pitch < 0.6, "about 30 degrees");
        // The keyboard's highest point is below the screens' bottom edge, and in front of the screens.
        let top = k.point((0.5, 0.0), 0.0);
        assert!(top.y < screen_bottom, "top {top:?} under {screen_bottom}");
        assert!(k.center.z > -1.5 && (k.width_m - KEYBOARD_WIDTH_M).abs() < 1e-6);
        // It is a keyboard on a desk: the front edge is nearer to the user than the back edge.
        assert!(k.point((0.5, 1.0), 0.0).z > top.z);
    }

    #[test]
    fn typing_target_is_named_with_two_macs_only() {
        let line = |n: &str| MacLine { name: n.into(), state: String::new(), warning: None };
        assert_eq!(typing_to(&[line("a")], 0), None);
        assert_eq!(typing_to(&[line("a"), line("studio")], 1), Some("Mac 2: studio".into()));
        assert_eq!(typing_to(&[line("a"), line("studio")], 5), Some("Mac 2: studio".into()), "focus clamped");
    }

    #[test]
    fn add_a_mac_only_with_room_and_live_macs() {
        assert!(can_add_mac(1, 1, true, false));
        assert!(!can_add_mac(0, 0, false, false), "no Mac");
        assert!(!can_add_mac(2, 2, true, false), "two is the most");
        assert!(!can_add_mac(1, 0, false, false), "test clips");
        assert!(!can_add_mac(2, 1, true, false), "a clip feed");
        assert!(!can_add_mac(1, 1, false, false), "no session now");
        assert!(!can_add_mac(1, 1, true, true), "the Connect page is open (adding, or the first Mac connecting)");
    }

    #[test]
    fn mac_line_words() {
        assert_eq!(mac_line_state(true, false, false), "connecting");
        assert_eq!(mac_line_state(true, true, true), "connected");
        assert_eq!(mac_line_state(false, false, true), "reconnecting");
        assert_eq!(mac_line_state(true, false, true), "reconnecting", "new session, not up yet");
        assert_eq!(mac_line_state(false, false, false), "reconnecting", "first try failed, retry pending");
    }

    #[test]
    fn mac_name_is_the_profile_name_or_the_host() {
        let servers = vec![new_profile("Studio".into(), "studio.local".into()),
            new_profile(String::new(), "mini.local".into())];
        assert_eq!(mac_name(&servers, "studio.local"), "Studio");
        assert_eq!(mac_name(&servers, "mini.local"), "mini.local", "a profile without a name");
        assert_eq!(mac_name(&servers, "10.0.0.7"), "10.0.0.7");
    }

    #[test]
    fn remove_feeds_by_index() {
        let mut v = vec!["a", "b", "c"];
        remove_at(&mut v, &[1]);
        assert_eq!(v, ["a", "c"]);
        remove_at(&mut v, &[0, 0, 7]);
        assert_eq!(v, ["c"], "repeats and indices past the end are fine");
        remove_at(&mut v, &[]);
        assert_eq!(v, ["c"]);
        remove_at(&mut v, &[0]);
        assert!(v.is_empty());
    }

    #[test]
    fn removal_forgets_routing_and_the_canvas() {
        let mut router = macs::Router::default();
        let mut held = macs::HeldKeys::default();
        let mut shapes = vec![CursorKind::Dot, CursorKind::Hidden];
        let mut layout = macs::combine(&[vec![Column { width: 100, tile_height: 16, tiles: 1, height: 16 }]]);
        assert!(layout.is_some());
        held.target(true, 65, 1);
        let mut converter = Some(5u8);
        after_removal(&mut router, &mut held, &mut shapes, &mut layout, &mut converter);
        assert!(layout.is_none() && converter.is_none() && shapes.is_empty());
        assert_eq!(held.target(false, 65, 0), 0, "the held key was forgotten");
    }
}
