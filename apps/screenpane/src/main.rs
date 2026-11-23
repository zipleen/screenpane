// SPDX-License-Identifier: AGPL-3.0-or-later
//! ScreenPane, milestone M0: connect to a Mac with pippin-core, ask for a virtual display, count the decoded
//! pictures per tile and log them. No picture on screen yet (that is M1, the XR front end).
//!
//! The password is read from the terminal only. It is never accepted as an argument or environment
//! variable, never logged and never written to disk (AGENTS.md, docs/security.md).

use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use crossbeam_channel::{RecvTimeoutError, Sender, unbounded};
use pippin_core::proto::handshake::SessionMode;
use pippin_core::proto::messages::DisplayRequest;
use pippin_core::rtp::assembler::HoldMode;
use pippin_core::rtp::rtcp::Recovery;
use pippin_core::session::{self, AfterLoss, Event, EventSink, Fps, OperatingPoint, Session};
use pippin_core::video::decoder::DecoderKind;
use tracing::{info, warn};

#[derive(Parser)]
#[command(version, about = "ScreenPane M0: connect to a Mac in High Performance mode and log decode stats")]
struct Cli {
    /// Host name or IPv4 address of the Mac.
    host: String,
    /// macOS account name.
    #[arg(short, long)]
    user: String,
    #[arg(long, default_value_t = 5900)]
    port: u16,
    /// Size of the virtual display in backing pixels, WIDTHxHEIGHT (at most 3840x2160).
    #[arg(long, default_value = "3840x2160", value_parser = parse_size)]
    pixels: (u32, u32),
    /// Backing pixels per point: 1 = flat, 2 = Retina.
    #[arg(long, default_value_t = 2.0)]
    scale: f64,
    /// Software decoder threads per tile decoder.
    #[arg(long, default_value_t = 4)]
    decode_threads: u32,
    /// Stop after this many seconds; 0 runs until the session ends or Ctrl-C.
    #[arg(long, default_value_t = 60)]
    seconds: u64,
    /// Append pippin's per-second metrics (JSON lines) to this file.
    #[arg(long)]
    stats_json: Option<PathBuf>,
    /// -v debug, -vv trace.
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    let n = |v: &str| v.parse::<u32>().map_err(|e| e.to_string());
    Ok((n(w)?, n(h)?))
}

/// Forwards session events to the main loop.
struct ChannelSink(Sender<Event>);

impl EventSink for ChannelSink {
    fn emit(&self, event: Event) {
        let _ = self.0.send(event);
    }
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

fn main() -> Result<()> {
    let cli = Cli::parse();
    let level = match cli.verbose {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| level.into()))
        .init();

    let host = resolve_ipv4(&cli.host, cli.port)?;
    let password = rpassword::prompt_password(format!("Password for {}@{}: ", cli.user, cli.host))
        .context("reading the password from the terminal")?;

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
        port: cli.port,
        user: cli.user.clone(),
        password,
        session_mode: SessionMode::Share,
        decoder: DecoderKind::Software,
        vaapi_device: None,
        decode_threads: cli.decode_threads,
        sync_tiles: true,
        warmup: true,
        on_auth: None,
        resumed: false,
        op: Arc::new(parking_lot::Mutex::new(op)),
        stats_json: cli.stats_json.clone(),
        control_fifo: None,
        audio: None,
    };
    let (w, h) = cli.pixels;
    let display = DisplayRequest::for_pixels(w, h, cli.scale);
    info!("asking for a virtual display of {}x{} points at {}x ({}x{} pixels)", display.width, display.height,
        display.scale, w, h);

    let (tx, rx) = unbounded();
    let session = Session::start(cfg, display, Arc::new(ChannelSink(tx)));
    let result = run(&session, &rx, cli.seconds);
    session.shutdown();
    result
}

fn run(session: &Session, rx: &crossbeam_channel::Receiver<Event>, seconds: u64) -> Result<()> {
    let start = Instant::now();
    let mut tick = Instant::now();
    let mut per_tile: Vec<u32> = Vec::new();
    let mut described: Vec<bool> = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Connected) => info!("connected"),
            Ok(Event::Canvas { width, height }) => info!("canvas {width}x{height}"),
            Ok(Event::Frame) => {
                for (tile, pic) in session.frames().take() {
                    if per_tile.len() <= tile {
                        per_tile.resize(tile + 1, 0);
                        described.resize(tile + 1, false);
                    }
                    per_tile[tile] += 1;
                    if !described[tile] {
                        described[tile] = true;
                        info!("tile {tile}: {}x{}, chroma {}x{}, {:?}, {} planes", pic.width, pic.height,
                            pic.chroma_width, pic.chroma_height, pic.layout, pic.layout.planes());
                    }
                }
            }
            Ok(Event::Cursor(_)) | Ok(Event::Reconfigure) => {}
            Ok(Event::Closed(msg)) => bail!("session closed: {}", msg.unwrap_or_else(|| "by the host".into())),
            Ok(Event::Lost(msg)) => bail!("connection lost: {msg}"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("session ended"),
        }
        if tick.elapsed() >= Duration::from_secs(1) {
            if !per_tile.is_empty() {
                let fps: Vec<String> = per_tile.iter().map(|n| n.to_string()).collect();
                info!("pictures/s per tile: [{}] (decoder: {})", fps.join(", "), session.decoder());
                per_tile.iter_mut().for_each(|n| *n = 0);
            }
            tick = Instant::now();
        }
        if seconds > 0 && start.elapsed() >= Duration::from_secs(seconds) {
            info!("stopping after {seconds} s");
            return Ok(());
        }
    }
}
