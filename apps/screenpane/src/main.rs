// SPDX-License-Identifier: AGPL-3.0-or-later
//! ScreenPane: Mac screen sharing (Apple High Performance mode) on the Steam Frame.
//!
//! * `screenpane stats` (M0): connect and log decode stats, no picture.
//! * `screenpane xr` (M1): show the Mac screen on a quad in XR. `--clip-dir` plays test clips instead of a Mac.
//!
//! The password is read from the terminal only. It is never accepted as an argument or environment variable,
//! never logged and never written to disk (AGENTS.md).

mod macs;
mod mic;
mod netstats;
mod settings;
mod stats;
mod steamvr;
mod vault;
mod xr;

use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use crossbeam_channel::{Receiver, unbounded};
use pippin_core::proto::handshake::SessionMode;
use pippin_core::proto::messages::DisplayRequest;
use pippin_core::rtp::assembler::HoldMode;
use pippin_core::rtp::rtcp::Recovery;
use pippin_core::session::{self, AfterLoss, Event, Fps, OperatingPoint, Session};
use pippin_core::video::decoder::DecoderKind;
use tracing::{info, warn};

/// The menu's "Log: Detailed" filter: per-tile picture lines and the Wi-Fi link (`docs/testing.md`).
pub const DEBUG_LOG_FILTER: &str = "info,pippin_core::session::media=debug";

/// Changes the log filter of the running app (set up by `main`).
type LogReload = Box<dyn Fn(tracing_subscriber::EnvFilter) -> bool + Send + Sync>;
static LOG_RELOAD: std::sync::OnceLock<LogReload> = std::sync::OnceLock::new();

/// Changes the log filter while the app runs (the menu's Debug tab). False if the filter is bad.
pub fn set_log_filter(filter: &str) -> bool {
    match (tracing_subscriber::EnvFilter::try_new(filter), LOG_RELOAD.get()) {
        (Ok(f), Some(reload)) => reload(f),
        _ => false,
    }
}

#[derive(Parser)]
#[command(version, about = "Mac screen sharing (Apple High Performance mode) on the Steam Frame")]
struct Cli {
    /// -v debug, -vv trace.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,
    /// Log filter (tracing EnvFilter syntax), for example
    /// `info,pippin_core::session::media=debug,screenpane::xr=debug`: the per-second decode and frame logs of each
    /// display. Also `log = ...` in the settings file (for the launcher), or RUST_LOG.
    #[arg(long, global = true)]
    log: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

// Built once at start-up: the size of the xr variant does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Cmd {
    /// Connect and log decode stats (no picture).
    Stats(stats::StatsArgs),
    /// Show the Mac screen in XR.
    Xr(xr::XrArgs),
}

/// How to reach the Mac.
#[derive(clap::Args, Clone)]
pub struct MacArgs {
    /// Host name or IPv4 address of the Mac.
    pub host: String,
    /// macOS account name.
    #[arg(short, long)]
    pub user: String,
    #[arg(long, default_value_t = 5900)]
    pub port: u16,
    /// Share the media ports (UDP 5900-5902) with a session to another Mac at the same time. Set by
    /// `stats --second-host` for both Macs (ADR 0011).
    #[arg(skip)]
    pub share_ports: bool,
    /// Size of the virtual display in backing pixels, WIDTHxHEIGHT (at most 3840x2160).
    #[arg(long, default_value = "3840x2160", value_parser = parse_size)]
    pub pixels: (u32, u32),
    /// Backing pixels per point: 1 = flat, 2 = Retina.
    #[arg(long, default_value_t = 2.0)]
    pub scale: f64,
    /// Software decoder threads.
    #[arg(long, default_value_t = 4)]
    pub decode_threads: u32,
    #[command(flatten)]
    pub session: SessionArgs,
}

/// Which Mac session to use, and its sound.
#[derive(clap::Args, Clone, Debug)]
pub struct SessionArgs {
    /// share: the screen of the user logged in at the Mac. separate: log in to a session of your own as --user.
    #[arg(long = "session", value_enum, default_value_t = SessionKind::Share)]
    pub kind: SessionKind,
    /// The Mac's sound on the Frame's speakers (AAC-ELD through libfdk-aac). off: the Mac sends no sound.
    #[arg(long, value_enum, default_value_t = Toggle::On)]
    pub audio: Toggle,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    On,
    Off,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    Share,
    Separate,
}

/// `stats.jsonl` -> `stats-3.jsonl` for n = 3: the metrics file of the n-th Mac (n >= 2; Mac 1 has the plain name).
pub fn nth_path(p: &std::path::Path, n: usize) -> PathBuf {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match p.extension() {
        Some(ext) => format!("{stem}-{n}.{}", ext.to_string_lossy()),
        None => format!("{stem}-{n}"),
    };
    p.with_file_name(name)
}

/// `stats.jsonl` -> `stats-2.jsonl`: the second Mac's metrics file.
pub fn second_path(p: &std::path::Path) -> PathBuf {
    nth_path(p, 2)
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    let n = |v: &str| v.parse::<u32>().map_err(|e| e.to_string());
    Ok((n(w)?, n(h)?))
}

fn resolve_ipv4(host: &str, port: u16) -> Result<Ipv4Addr> {
    (host, port)
        .to_socket_addrs()
        .with_context(|| format!("cannot resolve {host}"))?
        .find_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4.ip()),
            SocketAddr::V6(_) => None,
        })
        .with_context(|| format!("{host} has no IPv4 address (High Performance mode needs IPv4)"))
}

/// Asks for the password on the terminal and starts a pippin session. Events arrive on the returned channel.
pub fn connect(mac: &MacArgs, stats_json: Option<PathBuf>) -> Result<(Session, Receiver<Event>)> {
    let (cfg, request) = session_config(mac, stats_json)?;
    Ok(start_session(cfg, request, 1))
}

/// Starts a session (also for a reconnect, with `cfg.resumed` set) with `displays` Mac displays of `request` each
/// (1, or 2 as Apple's "two virtual displays": one video stream per display). Events arrive on the returned channel.
pub fn start_session(mut cfg: session::Config, request: DisplayRequest, displays: u32) -> (Session, Receiver<Event>) {
    let (tx, rx) = unbounded();
    cfg.two_displays = displays > 1;
    let sink = Arc::new(stats::ChannelSink(tx));
    // pippin's threads (receive, decode, libavcodec's slice threads) inherit the nice value and the CPU set of the
    // thread that starts the session: start it from a thread below the render loop's priority, kept off the
    // render core.
    let session = std::thread::scope(|s| s.spawn(|| {
        lower_this_thread(DECODE_NICE);
        if RENDER_CORE.load(std::sync::atomic::Ordering::Relaxed) {
            keep_off_render_core();
        }
        Session::start(cfg, request, sink)
    }).join()).expect("session start thread");
    (session, rx)
}

/// Keep one core free of decode threads for the render loop (`--decode-on-all-cores` turns it off).
pub static RENDER_CORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Takes the last CPU of the process's set out of this thread's set (threads it starts inherit it): the render
/// loop then always finds a fast core that the decoders do not use. With six decode threads on six cores, the
/// render thread's plane copy took 10-15 ms instead of 4 (2026-12-10, `taskset -c 2-7`, both Macs busy).
/// On the Frame the last CPUs are the fast ones (2-7 A720, 0-1 A520: `docs/spikes/decoder-spike.md`).
/// Needs three CPUs or more; else nothing changes.
fn keep_off_render_core() {
    #[cfg(target_os = "linux")]
    unsafe {
        let mut set = std::mem::zeroed::<libc::cpu_set_t>();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return;
        }
        let cpus: Vec<usize> = (0..libc::CPU_SETSIZE as usize).filter(|&c| libc::CPU_ISSET(c, &set)).collect();
        let (Some(&render), true) = (cpus.last(), cpus.len() >= 3) else { return };
        libc::CPU_CLR(render, &mut set);
        if libc::sched_setaffinity(libc::gettid(), std::mem::size_of::<libc::cpu_set_t>(), &set) == 0 {
            info!("session threads on CPUs {:?}; CPU {render} kept for the render loop", &cpus[..cpus.len() - 1]);
        } else {
            warn!("could not keep the session threads off CPU {render}: {}", std::io::Error::last_os_error());
        }
    }
}

/// Gives pippin's network receive threads (`video-rx`, `ctrl-rx`, ...) the calling thread's CPU set back (call it
/// from the render thread). They inherit the session threads' set without the render core; with the decoders
/// busy on the other cores, they then read the sockets too late and the socket buffer overflows: 200-1100
/// packets/s dropped, 20-50% loss, with both Macs showing video (2026-12-10 11:40). `done`: thread ids already
/// seen. Cheap: reads about 30 short files.
pub fn free_receive_threads(done: &mut std::collections::HashSet<i32>) {
    #[cfg(target_os = "linux")]
    unsafe {
        let Ok(tasks) = std::fs::read_dir("/proc/self/task") else { return };
        let mut set = std::mem::zeroed::<libc::cpu_set_t>();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return;
        }
        for t in tasks.flatten() {
            let Some(tid) = t.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
            if !done.insert(tid) {
                continue;
            }
            let name = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
            if !name.trim_end().ends_with("-rx") {
                continue;
            }
            if libc::sched_setaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0 {
                info!("receive thread {} ({tid}) may use every CPU again", name.trim_end());
            } else {
                warn!("receive thread {tid}: {}", std::io::Error::last_os_error());
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = done;
}

/// Nice value of the session's threads. The render loop stays at 0: when the cores are busy, it gets the CPU
/// first, so a frame is not late because of decoding (f1frame measured this on the Frame: decode at +5 removed the
/// slow render frames). Decode is still most of the CPU when the render loop is idle.
const DECODE_NICE: i32 = 5;

/// Sets the nice value of the calling thread (Linux: a per-thread value, inherited by threads it starts).
fn lower_this_thread(nice: i32) {
    #[cfg(target_os = "linux")]
    unsafe {
        if libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, nice) != 0 {
            warn!("could not lower the session threads' priority: {}", std::io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = nice;
}

/// Asks for the password on the terminal and makes the session settings. The password stays in memory only
/// (in the returned config, for reconnects).
pub fn session_config(mac: &MacArgs, stats_json: Option<PathBuf>) -> Result<(session::Config, DisplayRequest)> {
    let host = resolve_ipv4(&mac.host, mac.port)?;
    let password = rpassword::prompt_password(format!("Password for {}@{}: ", mac.user, mac.host))
        .context("reading the password from the terminal")?;
    config_with_password(mac, host, password, stats_json)
}

/// The session settings with a password typed elsewhere (the Connect page in XR). Memory only.
pub fn session_config_with(mac: &MacArgs, password: String, stats_json: Option<PathBuf>)
    -> Result<(session::Config, DisplayRequest)> {
    let host = resolve_ipv4(&mac.host, mac.port)?;
    config_with_password(mac, host, password, stats_json)
}

fn config_with_password(mac: &MacArgs, host: Ipv4Addr, password: String, stats_json: Option<PathBuf>)
    -> Result<(session::Config, DisplayRequest)> {
    let op = OperatingPoint {
        render_scale: 1.0,
        fps: Fps::Sixty,
        recovery: Recovery::FirPli,
        hold: HoldMode::Auto,
        ltr: true,
        after_loss: AfterLoss::Idr,
    };
    let cfg = session::Config {
        host,
        port: mac.port,
        share_ports: mac.share_ports,
        user: mac.user.clone(),
        password,
        session_mode: match mac.session.kind {
            SessionKind::Share => SessionMode::Share,
            SessionKind::Separate => SessionMode::Alt,
        },
        decoder: DecoderKind::Software,
        vaapi_device: None,
        decode_threads: mac.decode_threads,
        sync_tiles: true,
        warmup: true,
        on_auth: None,
        two_displays: false, // set by start_session
        resumed: false,
        op: Arc::new(parking_lot::Mutex::new(op)),
        stats_json,
        control_fifo: None,
        audio: match mac.session.audio {
            Toggle::On => pippin_core::audio::Player::new()
                .inspect(|_| info!("audio on"))
                .inspect_err(|e| warn!("no audio: {e:#}"))
                .ok(),
            Toggle::Off => None,
        },
    };
    let (w, h) = mac.pixels;
    let request = DisplayRequest::for_pixels(w, h, mac.scale);
    info!("asking for a virtual display of {}x{} points at {}x ({}x{} pixels)", request.width, request.height,
        request.scale, w, h);
    Ok((cfg, request))
}

fn main() -> Result<()> {
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let level = match cli.verbose {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    // The filter: --log, else the settings file's `log` (xr), else RUST_LOG, else -v.
    let init_log = |saved: Option<&str>| {
        let filter = match cli.log.as_deref().or(saved) {
            Some(f) => tracing_subscriber::EnvFilter::try_new(f).unwrap_or_else(|e| {
                eprintln!("bad log filter {f:?}: {e}; using {level}");
                level.into()
            }),
            None => tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| level.into()),
        };
        // The filter can change at run time (the menu's Debug tab): a reload layer.
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let (filter, handle) = tracing_subscriber::reload::Layer::new(filter);
        tracing_subscriber::registry().with(filter).with(tracing_subscriber::fmt::layer()).init();
        let _ = LOG_RELOAD.set(Box::new(move |f| handle.reload(f).is_ok()));
        // libavcodec's own messages go to stderr, one line per missing reference picture after a loss: tens of
        // thousands of lines a minute on a lossy link (seen 2026-12-10), each a write (and over ssh, a send).
        // pippin's own logs already count the losses and keyframe requests: keep libavcodec quiet.
        pippin_core::video::decoder::set_log_level(false);
    };
    match cli.cmd {
        Cmd::Stats(a) => {
            init_log(None);
            stats::main(a)
        }
        Cmd::Xr(mut a) => {
            let sub = matches.subcommand_matches("xr").expect("xr arguments");
            let typed = |id: &str| sub.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
            let saved = if a.no_settings {
                None
            } else {
                a.settings.clone().or_else(settings::Settings::default_path).map(|p| {
                    let s = settings::Settings::load(&p);
                    (p, s)
                })
            };
            init_log(saved.as_ref().and_then(|(_, s)| s.get_str("log")).filter(|f| !f.is_empty()));
            if let Some((p, s)) = &saved {
                info!("settings: {}", p.display());
                xr::apply_settings(&mut a, &typed, s);
            }
            xr::main(a, saved)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_stats_file_gets_a_suffix() {
        assert_eq!(second_path(std::path::Path::new("a/stats.jsonl")), PathBuf::from("a/stats-2.jsonl"));
        assert_eq!(second_path(std::path::Path::new("stats")), PathBuf::from("stats-2"));
        assert_eq!(nth_path(std::path::Path::new("a/stats.jsonl"), 3), PathBuf::from("a/stats-3.jsonl"));
    }
}
