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
use pippin_core::session::{Event, Session};
use pippin_core::video::decoder::{Layout, Picture};
use screenpane_decode::{ClipOptions, ClipPlayer, DecodeTimes, FRAME_FAST_CPUS, TileStore, pin_current_thread};
use screenpane_render::{CanvasLayout, Converter, PlaneData};
use screenpane_hid::{Hid, HidEvent, HidOptions, KeyboardLayout};
use screenpane_input::{Mouse, Pointer, PointerConfig, PointerEvent, Screen, Vec3};
use screenpane_xr::{FrameInput, Placement, Status, Xr};
use tracing::{info, warn};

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
    #[arg(long, default_value = "3840x2160", value_parser = crate::parse_size)]
    pub pixels: (u32, u32),
    #[arg(long, default_value_t = 2.0)]
    pub scale: f64,
    #[arg(long, default_value_t = 4)]
    pub decode_threads: u32,
    #[command(flatten)]
    pub session: crate::SessionArgs,
    /// Stop after this many seconds; 0 runs until the session ends or Ctrl-C.
    #[arg(long, default_value_t = 0)]
    pub seconds: u64,
    /// Screen width in metres.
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
    /// Debug: convert and submit even when the runtime shows nothing (headset not worn).
    #[arg(long)]
    pub always_draw: bool,
    /// Debug: after `--snapshot-after` seconds, save the converted picture as a PPM image here.
    #[arg(long)]
    pub snapshot: Option<PathBuf>,
    #[arg(long, default_value_t = 5)]
    pub snapshot_after: u64,
    /// Append pippin's per-second metrics (JSON lines) to this file (live only).
    #[arg(long)]
    pub stats_json: Option<PathBuf>,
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
    Live(Session),
}

pub fn main(args: XrArgs) -> Result<()> {
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    let store = Arc::new(TileStore::default());
    let times = Arc::new(DecodeTimes::default());
    let ended = Arc::new(AtomicBool::new(false));

    // The XR session first: if SteamVR is not there, fail before asking for a password.
    let mut xr = Xr::new("ScreenPane")?;
    if args.background == Background::Passthrough && !xr.passthrough_available() {
        warn!("passthrough: the runtime has no ALPHA_BLEND blend mode; the background stays black");
    }
    let mut converter: Option<Converter> = None;

    let (source, expected_tiles) = match &args.clip_dir {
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
            let mac = crate::MacArgs {
                host: args.host.clone().context("give a Mac host, or --clip-dir")?,
                user: args.user.clone().context("give --user")?,
                port: args.port,
                pixels: args.pixels,
                scale: args.scale,
                decode_threads: args.decode_threads,
                session: args.session.clone(),
            };
            // pippin's decoder thread inherits this mask: keep it off the slow cores.
            if let Err(e) = pin_current_thread(&FRAME_FAST_CPUS) {
                warn!("{e:#}");
            }
            let (session, rx) = crate::connect(&mac, args.stats_json.clone())?;
            let (s2, store2, ended2) = (session.clone(), store.clone(), ended.clone());
            let session_args = args.session.clone();
            std::thread::Builder::new().name("events".into()).spawn(move || {
                for ev in rx.iter() {
                    match ev {
                        Event::Frame => s2.frames().take().into_iter().for_each(|(t, p)| store2.put(t, p)),
                        Event::Canvas { width, height } => {
                            info!("canvas {width}x{height}");
                            store2.set_canvas(width, height);
                        }
                        Event::Connected => {
                            info!("connected");
                            crate::on_connected(&s2, &session_args);
                        }
                        Event::Closed(m) => {
                            warn!("session closed: {}", m.unwrap_or_else(|| "by the host".into()));
                            ended2.store(true, Ordering::Relaxed);
                        }
                        Event::Lost(m) => {
                            warn!("connection lost: {m}");
                            ended2.store(true, Ordering::Relaxed);
                        }
                        Event::Cursor(_) | Event::Reconfigure => {}
                    }
                }
            })?;
            (Source::Live(session), None)
        }
    };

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

    let placement = Placement { width_m: args.width_m, distance_m: args.distance_m, height_m: args.height_m };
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

    loop {
        let timed_out = args.seconds > 0 && start.elapsed() >= Duration::from_secs(args.seconds);
        if (STOP.load(Ordering::Relaxed) || timed_out || ended.load(Ordering::Relaxed)) && !exit_asked {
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

        // Pointer: the right hand when it points at the screen, else the left one.
        let screen = converter.as_ref().map(|c| {
            let l = c.layout();
            Screen {
                center: Vec3 { x: 0.0, y: placement.height_m, z: -placement.distance_m },
                width_m: placement.width_m,
                height_m: placement.width_m * l.height as f32 / l.width as f32,
                canvas: (l.width, l.height),
            }
        });
        // Keyboard and mouse: keys go to the Mac; the mouse moves the same pointer as the controller.
        if let Some(hid) = &hid {
            for ev in hid.events().try_iter() {
                let mut pointer_ev: Vec<PointerEvent> = Vec::new();
                match (ev, screen) {
                    (HidEvent::Key { down, keysym }, _) => {
                        keys_sent += 1;
                        if let Source::Live(session) = &source {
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
                    if let Source::Live(session) = &source {
                        session.pointer(ev.buttons, ev.x, ev.y);
                    }
                }
            }
        }
        let cursor = screen.and_then(|s| {
            let pos = last_pos?;
            let aimed = last_hands.iter().any(|h| h.ray.is_some_and(|r| s.hit(&r).is_some()));
            let moused = mouse_used.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
            (aimed || moused).then(|| (pos.0 as f32 / s.canvas.0 as f32, pos.1 as f32 / s.canvas.1 as f32))
        });
        let frame_input = FrameInput { placement, cursor, cursor_m: 0.012 * placement.distance_m / 1.5,
            force: args.always_draw, passthrough: args.background == Background::Passthrough };

        let has_new = pending.iter().any(Option::is_some);
        let info = match converter.as_mut() {
            Some(conv) if has_new => {
                let pending = &mut pending;
                let draw_ms = &mut draw_ms;
                let gpu_ms = &mut gpu_ms;
                xr.frame(frame_input, Some(&mut |image, bgr| {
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
            _ => xr.frame(frame_input, None)?,
        };
        if let Some(s) = screen {
            last_hands = info.hands;
            let active = if info.hands[1].ray.is_some_and(|r| s.hit(&r).is_some()) { 1 } else { 0 };
            for mut ev in pointer.update(&s, &info.hands[active], info.dt) {
                ev.buttons |= mouse.buttons();
                mouse.follow((ev.x, ev.y));
                last_pos = Some((ev.x, ev.y));
                pointer_events += 1;
                if let Source::Live(session) = &source {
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

    drop(converter);
    if let Source::Live(s) = source {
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
    for px in rgba.chunks_exact(4) {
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
