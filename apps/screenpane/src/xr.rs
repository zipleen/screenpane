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
use screenpane_render::{CanvasLayout, Converter, PlaneData};
use screenpane_hid::{Hid, HidEvent, HidOptions, KeyboardLayout};
use pippin_core::proto::messages::DisplayRequest;
use screenpane_input::{Layout as Arrangement, Mouse, Mover, Pointer, PointerConfig, PointerEvent, Screen, Surface,
    Vec3, rotate_y};
use screenpane_render::menu::MenuRenderer;
use screenpane_ui::{Action, ConnectState, Field, Menu, MenuState, TextKey};

use crate::settings::Settings;
use screenpane_xr::{CursorDraw, FrameInput, Status, Xr};
use tracing::{debug, info, warn};

#[derive(clap::Args)]
pub struct XrArgs {
    /// Play test clips from this folder (band0.hevc, band1.hevc, ...) instead of connecting to a Mac.
    #[arg(long, conflicts_with_all = ["host", "user"])]
    pub clip_dir: Option<PathBuf>,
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
    /// Virtual display size in backing pixels, WIDTHxHEIGHT (default: 3840x2160, or 7680x2160 with
    /// `--layout dual`). With `--resolution dynamic`: the largest size asked for.
    #[arg(long, value_parser = crate::parse_size)]
    pub pixels: Option<(u32, u32)>,
    /// fixed: ask for `--pixels` once. dynamic: the virtual display follows the screen size (resize it with
    /// grip + stick left/right): a bigger screen shows more of the desktop, at the same text size.
    #[arg(long, value_enum, default_value_t = Resolution::Fixed)]
    pub resolution: Resolution,
    /// single: one screen. dual: one wide virtual display shown as two screens side by side (asks the Mac for
    /// 7680x2160; whether macOS allows more than 3840x2160 is not known yet).
    #[arg(long, value_enum, default_value_t = LayoutKind::Single)]
    pub layout: LayoutKind,
    #[arg(long, default_value_t = 2.0)]
    pub scale: f64,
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
    /// Canvas pixels per mouse count (the 4K canvas has 2 pixels per Mac point).
    #[arg(long, default_value_t = 2.0)]
    pub mouse_speed: f32,
    /// Background behind the screen: the room (passthrough, if SteamVR offers it) or black.
    #[arg(long, value_enum, default_value_t = Background::Passthrough)]
    pub background: Background,
    /// Saved settings file (default `~/.config/screenpane/settings.conf`). Options you do not type come from it;
    /// it is written when the app ends. It never holds the password.
    #[arg(long)]
    pub settings: Option<PathBuf>,
    /// Do not read or write the settings file.
    #[arg(long)]
    pub no_settings: bool,
    /// Start with the menu open (the left controller's menu button opens and closes it).
    #[arg(long)]
    pub menu_open: bool,
    /// Debug: convert and submit even when the runtime shows nothing (headset not worn).
    #[arg(long)]
    pub always_draw: bool,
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
    /// Append pippin's per-second metrics (JSON lines) to this file (live only).
    #[arg(long)]
    pub stats_json: Option<PathBuf>,
}

/// Size of the menu image (pixels) and panel width (metres).
const MENU_PX: (u32, u32) = (1200, 960);
const MENU_WIDTH_M: f32 = 0.6;

/// The menu panel: in front of the user, below the middle of the screens, facing them.
fn menu_panel(a: &Arrangement) -> Screen {
    let d = (a.distance_m - 0.3).clamp(0.45, 0.8);
    let c = rotate_y(Vec3 { x: 0.0, y: 0.0, z: -d }, a.yaw);
    Screen { center: Vec3 { x: c.x, y: a.height_m - 0.3, z: c.z }, yaw: a.yaw, width_m: MENU_WIDTH_M,
        height_m: MENU_WIDTH_M * MENU_PX.1 as f32 / MENU_PX.0 as f32, u_range: (0.0, 1.0) }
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
    host: String,
    user: String,
    password: String,
    focus: Field,
    error: Option<String>,
    busy: bool,
}

impl ConnectForm {
    fn field(&mut self) -> &mut String {
        match self.focus {
            Field::Host => &mut self.host,
            Field::User => &mut self.user,
            Field::Password => &mut self.password,
        }
    }

    fn state(&self) -> ConnectState {
        ConnectState { host: self.host.clone(), user: self.user.clone(), password_len: self.password.chars().count(),
            focus: self.focus, error: self.error.clone(), busy: self.busy }
    }
}

/// Overwrites a password before it is dropped.
fn wipe(s: &mut String) {
    // SAFETY: zero bytes are valid UTF-8.
    unsafe { s.as_mut_vec().fill(0) };
    s.clear();
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Fixed,
    Dynamic,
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

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    Passthrough,
    Black,
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// Keeps the source alive while the loop runs.
enum Source {
    Clip(#[allow(dead_code)] ClipPlayer),
    Live(Box<Live>),
    /// No Mac yet: the Connect page is shown.
    Waiting,
}

impl Source {
    /// The live session, while one is up.
    fn session(&self) -> Option<&Session> {
        match self {
            Source::Live(l) => l.session.as_ref(),
            Source::Clip(_) | Source::Waiting => None,
        }
    }
}

/// A live Mac session that comes back by itself after a drop.
struct Live {
    /// Settings with the password (memory only), for reconnects.
    cfg: session::Config,
    /// The display size to ask for (also after a reconnect).
    request: DisplayRequest,
    session: Option<Session>,
    rx: Option<Receiver<Event>>,
    reconnector: Reconnector,
    retry_due: Option<Instant>,
    session_args: crate::SessionArgs,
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
    fn start(cfg: session::Config, request: DisplayRequest, reconnect: bool, session_args: crate::SessionArgs)
        -> Self {
        let (session, rx) = crate::start_session(cfg.clone(), request);
        Self { cfg, request, session: Some(session), rx: Some(rx), reconnector: Reconnector::new(reconnect),
            retry_due: None, session_args }
    }

    /// Handles the session's events; reconnects when it is time.
    fn poll(&mut self, store: &TileStore) -> LiveNews {
        let mut news = LiveNews::default();
        if self.retry_due.is_some_and(|t| Instant::now() >= t) {
            self.retry_due = None;
            info!("reconnecting");
            let cfg = session::Config { resumed: true, ..self.cfg.clone() };
            let (session, rx) = crate::start_session(cfg, self.request);
            (self.session, self.rx) = (Some(session), Some(rx));
            news.restarted = true;
        }
        let events: Vec<Event> = self.rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for ev in events {
            match ev {
                Event::Frame => {
                    if let Some(s) = &self.session {
                        s.frames().take().into_iter().for_each(|(t, p)| store.put(t, p));
                    }
                    self.reconnector.video();
                }
                Event::Canvas { width, height } => {
                    info!("canvas {width}x{height}");
                    store.set_canvas(width, height);
                }
                Event::Connected => {
                    info!("{}", if self.reconnector.reconnecting() { "reconnected" } else { "connected" });
                    self.reconnector.connected();
                    news.connected = true;
                    if let Some(s) = &self.session {
                        crate::on_connected(s, &self.session_args);
                    }
                }
                Event::Cursor(c) => news.cursors.push(c),
                Event::Reconfigure => {
                    if let Some(s) = &self.session {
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
    num("height_m", &mut a.height_m);
    if !typed("layout") && let Some(v) = pick(s, "layout") {
        a.layout = v;
    }
    if !typed("resolution") && let Some(v) = pick(s, "resolution") {
        a.resolution = v;
    }
    if !typed("background") && let Some(v) = pick(s, "background") {
        a.background = v;
    }
    if !typed("curtain") && let Some(v) = pick(s, "curtain") {
        a.session.curtain = v;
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
fn mac_args(a: &XrArgs, host: String, user: String, pixels: (u32, u32)) -> crate::MacArgs {
    crate::MacArgs { host, user, port: a.port, pixels, scale: a.scale, decode_threads: a.decode_threads,
        session: a.session.clone() }
}

/// Connect from the Connect page: the session starts with the typed password, which is then wiped from the form.
fn connect_now(form: &mut Option<ConnectForm>, source: &mut Source, args: &XrArgs, pixels: (u32, u32)) {
    let Some(f) = form.as_mut().filter(|f| !f.busy) else { return };
    if f.host.trim().is_empty() || f.user.trim().is_empty() || f.password.is_empty() {
        f.error = Some("Type the Mac, the account and the password.".into());
        return;
    }
    let mac = mac_args(args, f.host.trim().to_owned(), f.user.trim().to_owned(), pixels);
    match crate::session_config_with(&mac, std::mem::take(&mut f.password), args.stats_json.clone()) {
        Ok((cfg, request)) => {
            info!("connecting to {}", mac.host);
            f.error = None;
            f.busy = true;
            *source = Source::Live(Box::new(Live::start(cfg, request, args.reconnect == crate::Toggle::On,
                args.session.clone())));
        }
        Err(e) => f.error = Some(format!("{e:#}")),
    }
}

/// The name clap uses for a value (`dual`, `passthrough`, ...).
fn value_name<T: clap::ValueEnum>(v: T) -> String {
    v.to_possible_value().map(|p| p.get_name().to_owned()).unwrap_or_default()
}

pub fn main(mut args: XrArgs, saved: Option<(PathBuf, Settings)>) -> Result<()> {
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    let store = Arc::new(TileStore::default());
    let times = Arc::new(DecodeTimes::default());
    let mut ended = false;

    // The XR session first: if SteamVR is not there, fail before asking for a password.
    let mut xr = Xr::new("ScreenPane")?;
    if args.background == Background::Passthrough && !xr.passthrough_available() {
        warn!("passthrough: the runtime has no ALPHA_BLEND blend mode; the background stays black");
    }
    let mut converter: Option<Converter> = None;
    let panels = match args.layout {
        LayoutKind::Single => 1,
        LayoutKind::Dual => 2,
    };
    let mut arrangement = Arrangement { yaw: 0.0, height_m: args.height_m, distance_m: args.distance_m,
        width_m: args.width_m * panels as f32, panels, gap_m: 0.02 };
    let max_pixels = args.pixels.unwrap_or((3840 * panels, 2160));
    if max_pixels.0 > DisplayRequest::MAX_BACKING.0 || max_pixels.1 > DisplayRequest::MAX_BACKING.1 {
        DisplayRequest::set_max_backing(max_pixels.0, max_pixels.1);
    }
    // The largest display for a number of panels: --pixels for the layout we started with, else 4K per panel.
    let max_for = |n: u32| if n == panels { max_pixels } else { (3840 * n, 2160) };
    let fit = |(w, h): (u32, u32)| (w.min(max_pixels.0), h.min(max_pixels.1));
    let first_pixels = match args.resolution {
        Resolution::Fixed => max_pixels,
        Resolution::Dynamic => fit(arrangement.dynamic_pixels(args.scale as f32)),
    };

    let (mut source, expected_tiles) = match &args.clip_dir {
        Some(dir) => {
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
            // One fast core per tile, like the stage 1 soak (cores 2, 3, 4, 7).
            let cpus = [2usize, 3, 4, 7].iter().map(|&c| vec![c]).collect();
            let n = files.len() as u32;
            let player = ClipPlayer::start(
                ClipOptions { files, fps: args.clip_fps, threads_per_tile: 1, cpus },
                store.clone(), times.clone())?;
            (Source::Clip(player), Some(n))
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
                    args.user.clone().context("give --user")?, first_pixels);
                let (cfg, request) = crate::session_config(&mac, args.stats_json.clone())?;
                let live = Live::start(cfg, request, args.reconnect == crate::Toggle::On, args.session.clone());
                (Source::Live(Box::new(live)), None)
            } else {
                info!("waiting for the password on the Connect page");
                (Source::Waiting, None)
            }
        }
    };
    // The Connect page, while there is no Mac (password typed in XR).
    let mut form = matches!(source, Source::Waiting).then(|| ConnectForm {
        host: args.host.clone().unwrap_or_default(),
        user: args.user.clone().unwrap_or_default(),
        password: String::new(),
        focus: if args.host.is_none() { Field::Host } else if args.user.is_none() { Field::User } else { Field::Password },
        error: None,
        busy: false,
    });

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
    let mut background = args.background;
    let mut resolution = args.resolution;
    let mut curtain_on = args.session.curtain == crate::Curtain::On;
    // The menu: open or not, the left menu button last frame, the pointer on it.
    let mut menu_open = args.menu_open;
    let mut menu_button = false;
    let mut menu: Option<(Menu, MenuRenderer)> = None;
    let mut menu_pointer: Option<(f32, f32)> = None;
    let mut menu_pressed = false;
    let mut last_dt = 0.0f32;
    let mut last_head = None;
    let mut cursor_shape = CursorKind::Dot;
    // Dynamic resolution: the size last asked for, and when the screen size last changed.
    let mut asked = first_pixels;
    let mut resized_at: Option<Instant> = None;
    let start = Instant::now();
    let mut pending: Vec<Option<Picture>> = Vec::new();
    let mut second = Instant::now();
    let (mut frames, mut wanted, mut drawn) = (0u32, 0u32, 0u32);
    let mut draw_ms: Vec<f32> = Vec::new();
    let mut gpu_ms: Vec<f32> = Vec::new();
    let mut exit_asked = false;
    let mut pointer = Pointer::new(PointerConfig::default());
    let mut pointer_events = 0u32;
    let mut last_hands = [screenpane_input::Hand::default(); 2];
    let mut snapshot_done = false;
    // The live session in use was started from the Connect page; it ended (back to the page).
    let mut from_page = form.is_some();
    let mut ended_live = false;

    loop {
        let timed_out = args.seconds > 0 && start.elapsed() >= Duration::from_secs(args.seconds);
        // Live session: events, reconnects, cursor shapes.
        if let Source::Live(live) = &mut source {
            let news = live.poll(&store);
            if news.connected
                && let Some(mut f) = form.take()
            {
                // Connected from the Connect page: remember where (for the settings), forget the password.
                args.host = Some(std::mem::take(&mut f.host));
                args.user = Some(std::mem::take(&mut f.user));
                wipe(&mut f.password);
                menu_open = false;
            }
            if let Some(reason) = news.ended {
                warn!("session ended: {reason}");
                if args.password_prompt == PasswordPrompt::Xr || from_page {
                    // Back to the Connect page with the reason (a wrong password, the Mac went away).
                    let f = form.get_or_insert_with(|| ConnectForm { host: args.host.clone().unwrap_or_default(),
                        user: args.user.clone().unwrap_or_default(), password: String::new(), focus: Field::Password,
                        error: None, busy: false });
                    wipe(&mut f.password);
                    f.error = Some(reason);
                    f.busy = false;
                    f.focus = Field::Password;
                    ended_live = true;
                } else {
                    ended = true;
                }
            }
            if news.restarted {
                // The Mac forgot held keys and buttons with the old session.
                let _ = mouse.release(0);
                pointer = Pointer::new(PointerConfig::default());
            }
            for c in news.cursors.into_iter().filter(|_| !ended_live) {
                cursor_shape = match (c.width, c.height, &c.rgba) {
                    (0, _, _) | (_, 0, _) => CursorKind::Hidden,
                    (w, h, Some(rgba)) if c.fresh || !xr.has_cursor_shape(c.cache_id) => {
                        let hot = (c.hotspot.0.min(w - 1) as u32, c.hotspot.1.min(h - 1) as u32);
                        match xr.set_cursor_shape(c.cache_id, w as u32, h as u32, hot, rgba) {
                            Ok(()) => CursorKind::Mac(c.cache_id),
                            Err(e) => {
                                debug!("cursor shape: {e:#}");
                                CursorKind::Dot
                            }
                        }
                    }
                    _ if xr.has_cursor_shape(c.cache_id) => CursorKind::Mac(c.cache_id),
                    _ => CursorKind::Dot,
                };
            }
        }
        if ended_live {
            ended_live = false;
            source = Source::Waiting;
            drop(converter.take());
            store.take();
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
                log_second(&mut second, &store, &times, &mut frames, &mut wanted, &mut drawn, &mut draw_ms, &mut gpu_ms);
                continue;
            }
            Status::Running => {}
        }

        for (tile, pic) in store.take() {
            if pending.len() <= tile {
                pending.resize_with(tile + 1, || None);
            }
            pending[tile] = Some(pic);
        }

        // Canvas geometry from the first pictures (and the live canvas size).
        if let Some(first) = pending.iter().flatten().next() {
            if first.layout != Layout::Planar {
                bail!("picture layout {:?}: only planar 4:4:4 is supported", first.layout);
            }
            let (width, tile_height) = (first.width, first.height);
            let (height, tiles) = match (store.canvas(), expected_tiles) {
                (Some((_, h)), _) => (h, h.div_ceil(tile_height)),
                (None, Some(n)) => (n * tile_height, n),
                (None, None) => (tile_height * 4, 4),
            };
            let layout = CanvasLayout { width, tile_height, tiles, height };
            if converter.as_ref().is_none_or(|c| c.layout() != layout) {
                info!("canvas layout {layout:?}");
                drop(converter.take()); // free the old Vulkan objects first
                converter = Some(Converter::new(xr.vk(), layout)?);
                xr.ensure_quad(width, height)?;
            }
        }

        // The screens for this frame.
        let screen: Option<Surface> = converter.as_ref().map(|c| arrangement.surface((c.layout().width,
            c.layout().height)));
        // Keyboard and mouse: keys go to the Mac (or to the Connect page); the mouse moves the same pointer as the
        // controller.
        let mut typed: Vec<TextKey> = Vec::new();
        if let Some(hid) = &hid {
            for ev in hid.events().try_iter() {
                let mut pointer_ev: Vec<PointerEvent> = Vec::new();
                match (ev, screen.as_ref()) {
                    (HidEvent::Key { down: true, keysym }, _) if form.is_some() => {
                        if let Some(k) = screenpane_ui::text_key(keysym) {
                            typed.push(k);
                        }
                    }
                    (HidEvent::Key { .. }, _) if form.is_some() => {}
                    (HidEvent::Key { down, keysym }, _) => {
                        keys_sent += 1;
                        if let Some(session) = source.session() {
                            session.key(down, keysym);
                        }
                    }
                    (HidEvent::Motion { dx, dy }, Some(s)) => {
                        pointer_ev.extend(mouse.motion(s.canvas, dx, dy, args.mouse_speed, pointer.buttons()));
                    }
                    (HidEvent::Button { button, down }, Some(s)) => {
                        pointer_ev.extend(mouse.button(s.canvas, button, down, pointer.buttons()));
                    }
                    (HidEvent::Wheel(n), Some(s)) => pointer_ev.extend(mouse.wheel(s.canvas, n, pointer.buttons())),
                    (HidEvent::Forwarding(false), _) => pointer_ev.extend(mouse.release(pointer.buttons())),
                    _ => {}
                }
                for ev in pointer_ev {
                    pointer.follow((ev.x, ev.y));
                    mouse_used = Some(Instant::now());
                    last_pos = Some((ev.x, ev.y));
                    pointer_events += 1;
                    if let Some(session) = source.session() {
                        session.pointer(ev.buttons, ev.x, ev.y);
                    }
                }
            }
        }
        let cursor = screen.as_ref().and_then(|s| {
            let pos = last_pos?;
            let aimed = last_hands.iter().any(|h| h.ray.is_some_and(|r| s.hit(&r).is_some()));
            let moused = mouse_used.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
            if !(aimed || moused) || mover.grabbing().is_some() || cursor_shape == CursorKind::Hidden {
                return None;
            }
            let uv = (pos.0 as f32 / s.canvas.0 as f32, pos.1 as f32 / s.canvas.1 as f32);
            // 5 mm in front of the screen, so it is never hidden by it.
            let (i, at) = s.locate(uv, 0.005)?;
            let panel = &s.panels[i];
            // The Mac's shape at the canvas scale (shape pixels taken as canvas pixels: unverified).
            let m_per_px = panel.width_m / ((panel.u_range.1 - panel.u_range.0) * s.canvas.0 as f32);
            let shape = match cursor_shape {
                CursorKind::Mac(id) => Some((id, m_per_px)),
                _ => None,
            };
            Some(CursorDraw { at, yaw: panel.yaw, shape })
        });
        // The menu: draw it while open, then act on what was chosen.
        let mut actions = Vec::new();
        if menu_open {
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
                let status = match &source {
                    Source::Clip(_) => "Test clips (no Mac)".to_owned(),
                    Source::Waiting => "Not connected".to_owned(),
                    Source::Live(l) => format!("{} {}", if l.session.is_some() { "Mac" } else { "Reconnecting to" },
                        args.host.as_deref().unwrap_or("?")),
                };
                let state = MenuState {
                    status,
                    passthrough: background == Background::Passthrough,
                    curtain: (matches!(source, Source::Live(_)) && args.session.kind == crate::SessionKind::Share)
                        .then_some(curtain_on),
                    dual: arrangement.panels == 2,
                    dynamic_resolution: resolution == Resolution::Dynamic,
                    width_m: arrangement.width_m / arrangement.panels as f32,
                    distance_m: arrangement.distance_m,
                    height_m: arrangement.height_m,
                    connect: form.as_ref().map(ConnectForm::state),
                };
                let (a, mut f) = m.frame(&state, menu_pointer, menu_pressed, last_dt);
                actions = a;
                if let Err(e) = xr.draw_menu(&mut |i| r.draw(i, &f.primitives, &mut f.textures_delta, f.pixels_per_point)) {
                    warn!("menu: {e:#}");
                }
                f.discard();
            }
        }
        let mut new_pixels = false;
        actions.extend(typed.into_iter().map(Action::Key));
        for a in actions {
            match a {
                // Never logged: they are what the user types (the password too).
                Action::Key(_) => {}
                a => info!("menu: {a:?}"),
            }
            match a {
                Action::Focus(f) => {
                    if let Some(form) = form.as_mut() {
                        form.focus = f;
                    }
                }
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
                        connect_now(&mut form, &mut source, &args, first_pixels);
                        from_page = true;
                    }
                }
                Action::Connect => {
                    connect_now(&mut form, &mut source, &args, first_pixels);
                    from_page = true;
                }
                Action::Passthrough(on) => background = if on { Background::Passthrough } else { Background::Black },
                Action::Curtain(on) => {
                    curtain_on = on;
                    if let Source::Live(live) = &mut source {
                        live.session_args.curtain = if on { crate::Curtain::On } else { crate::Curtain::Off };
                        if let Some(s) = &live.session {
                            s.set_curtain(on, &args.session.curtain_note);
                        }
                    }
                }
                Action::Dual(on) => {
                    let per = arrangement.width_m / arrangement.panels as f32;
                    arrangement.panels = if on { 2 } else { 1 };
                    arrangement.width_m = per * arrangement.panels as f32;
                    new_pixels = true;
                }
                Action::DynamicResolution(on) => {
                    resolution = if on { Resolution::Dynamic } else { Resolution::Fixed };
                    new_pixels = true;
                }
                Action::Width(w) => {
                    arrangement.width_m = w * arrangement.panels as f32;
                    resized_at = Some(Instant::now());
                }
                Action::Distance(d) => arrangement.distance_m = d,
                Action::Height(h) => arrangement.height_m = h,
                Action::Recentre => {
                    if let Some(head) = &last_head {
                        let h: &screenpane_input::Ray = head;
                        let f = h.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
                        arrangement.yaw = (-f.x).atan2(-f.z);
                        arrangement.height_m = h.position.y;
                    }
                }
                Action::Close => menu_open = form.is_some(),
                Action::Quit => STOP.store(true, Ordering::Relaxed),
            }
        }
        // A new layout or resolution mode: ask the Mac for the matching display size now.
        if new_pixels {
            let max = max_for(arrangement.panels);
            if max.0 > DisplayRequest::max_backing().0 || max.1 > DisplayRequest::max_backing().1 {
                DisplayRequest::set_max_backing(max.0, max.1);
            }
            let want = match resolution {
                Resolution::Fixed => max,
                Resolution::Dynamic => {
                    let d = arrangement.dynamic_pixels(args.scale as f32);
                    (d.0.min(max.0), d.1.min(max.1))
                }
            };
            if let Source::Live(live) = &mut source
                && want != asked
            {
                let req = DisplayRequest::for_pixels(want.0, want.1, args.scale);
                info!("asking for {}x{} points ({}x{} pixels)", req.width, req.height, want.0, want.1);
                live.request = req;
                if live.session.as_ref().is_some_and(|s| s.resize(req)) {
                    asked = want;
                }
            }
        }
        let frame_input = FrameInput {
            menu: menu_open.then(|| menu_panel(&arrangement)),
            panels: screen.as_ref().map(|s| s.panels.clone()).unwrap_or_default(),
            cursor,
            cursor_m: 0.012 * arrangement.distance_m / 1.5,
            force: args.always_draw,
            passthrough: background == Background::Passthrough,
        };

        let has_new = pending.iter().any(Option::is_some);
        let info = match converter.as_mut() {
            Some(conv) if has_new => {
                let pending = &mut pending;
                let draw_ms = &mut draw_ms;
                let gpu_ms = &mut gpu_ms;
                xr.frame(&frame_input, Some(&mut |image, bgr| {
                    let t0 = Instant::now();
                    conv.wait_idle()?;
                    if let Some(ms) = conv.take_gpu_ms() {
                        gpu_ms.push(ms);
                    }
                    for (tile, slot) in pending.iter_mut().enumerate() {
                        if let Some(pic) = slot.take() {
                            let planes = [0, 1, 2].map(|i| {
                                let p = pic.plane(i);
                                PlaneData { data: p.data, stride: p.stride as usize, width: p.width, height: p.height }
                            });
                            conv.put_tile(tile as u32, planes)?;
                        }
                    }
                    conv.submit(image, bgr)?;
                    if bgr {
                        tracing::debug!("swapchain is BGRA");
                    }
                    draw_ms.push(t0.elapsed().as_secs_f32() * 1000.0);
                    Ok(())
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
        // The ray on the menu: it gets the pointer (right hand first), and the Mac does not.
        let on_menu = menu_open.then(|| {
            let panel = menu_panel(&arrangement);
            [1, 0].into_iter().find_map(|i| {
                let h = info.hands[i];
                h.ray.and_then(|r| panel.hit_local(&r)).map(|(_, uv)| (uv, h.select))
            })
        }).flatten();
        (menu_pointer, menu_pressed) = match on_menu {
            Some((uv, pressed)) => (Some(uv), pressed),
            None => (None, false),
        };
        if let Some(s) = &screen {
            last_hands = info.hands;
            let before = arrangement;
            if mover.update(&mut arrangement, s, &info.hands, info.head.as_ref(), info.dt)
                && arrangement.width_m != before.width_m
            {
                resized_at = Some(Instant::now());
            }
        }
        // Dynamic resolution: ask for the new size once the screen size has not changed for 0.7 s.
        if resolution == Resolution::Dynamic
            && let (Some(t), Source::Live(live)) = (resized_at, &mut source)
            && t.elapsed() >= Duration::from_millis(700)
            && mover.grabbing().is_none()
        {
            resized_at = None;
            let max = max_for(arrangement.panels);
            let d = arrangement.dynamic_pixels(args.scale as f32);
            let want = (d.0.min(max.0), d.1.min(max.1));
            if want != asked {
                let req = DisplayRequest::for_pixels(want.0, want.1, args.scale);
                info!("dynamic resolution: asking for {}x{} points ({}x{} pixels)", req.width, req.height,
                    want.0, want.1);
                live.request = req;
                if live.session.as_ref().is_some_and(|s| s.resize(req)) {
                    asked = want;
                }
            }
        }
        // Pointer: the right hand when it points at the screen, else the left one; none while a screen is held.
        if let Some(s) = screen.as_ref().filter(|_| mover.grabbing().is_none() && on_menu.is_none()) {
            let active = if info.hands[1].ray.is_some_and(|r| s.hit(&r).is_some()) { 1 } else { 0 };
            for mut ev in pointer.update(s, &info.hands[active], info.dt) {
                ev.buttons |= mouse.buttons();
                mouse.follow((ev.x, ev.y));
                last_pos = Some((ev.x, ev.y));
                pointer_events += 1;
                if let Some(session) = source.session() {
                    session.pointer(ev.buttons, ev.x, ev.y);
                }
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
        log_second(&mut second, &store, &times, &mut frames, &mut wanted, &mut drawn, &mut draw_ms, &mut gpu_ms);
    }

    if let Some((path, mut s)) = saved {
        s.set("width_m", format!("{:.3}", arrangement.width_m / arrangement.panels as f32));
        s.set("distance_m", format!("{:.3}", arrangement.distance_m));
        s.set("height_m", format!("{:.3}", arrangement.height_m));
        s.set("layout", value_name(if arrangement.panels == 2 { LayoutKind::Dual } else { LayoutKind::Single }));
        s.set("resolution", value_name(resolution));
        s.set("background", value_name(background));
        s.set("curtain", value_name(if curtain_on { crate::Curtain::On } else { crate::Curtain::Off }));
        s.set("keyboard_layout", &args.keyboard_layout);
        s.set("keyboard_variant", &args.keyboard_variant);
        if matches!(source, Source::Live(_)) {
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
    drop(converter);
    if let Source::Live(live) = source
        && let Some(s) = live.session
    {
        s.shutdown();
    }
    info!("done after {:.1} s", start.elapsed().as_secs_f32());
    Ok(())
}

/// Writes RGBA bytes as a binary PPM (RGB) image.
fn write_ppm(path: &std::path::Path, l: CanvasLayout, rgba: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(f, "P6\n{} {}\n255\n", l.width, l.height)?;
    for px in rgba.as_chunks::<4>().0 {
        f.write_all(&px[..3])?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn log_second(second: &mut Instant, store: &TileStore, times: &DecodeTimes, frames: &mut u32, wanted: &mut u32,
    drawn: &mut u32, draw_ms: &mut Vec<f32>, gpu_ms: &mut Vec<f32>) {
    if second.elapsed() < Duration::from_secs(1) {
        return;
    }
    *second = Instant::now();
    let pics = store.take_counts();
    let dec: Vec<String> = times.take().iter().map(|s| format!("{:.1}/{:.1}/{:.1}", s.p50, s.p95, s.max)).collect();
    let q = |v: &mut Vec<f32>, q: f32| {
        v.sort_by(f32::total_cmp);
        v.get(((v.len() as f32 * q) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0)
    };
    info!("xr frames {frames} (render {wanted}, drawn {drawn}) | pictures/tile {pics:?} | draw cpu ms p50 {:.1} \
        p95 {:.1} | gpu ms p50 {:.1} p95 {:.1} | decode ms p50/p95/max per tile [{}]", q(draw_ms, 0.5),
        q(draw_ms, 0.95), q(gpu_ms, 0.5), q(gpu_ms, 0.95), dec.join(", "));
    gpu_ms.clear();
    *frames = 0;
    *wanted = 0;
    *drawn = 0;
    draw_ms.clear();
}
