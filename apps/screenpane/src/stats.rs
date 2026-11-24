// SPDX-License-Identifier: AGPL-3.0-or-later
//! `screenpane stats` (milestone M0): connect to a Mac with pippin-core, ask for a virtual display, count the decoded
//! pictures per tile and log them. No picture on screen yet (that is M1, the XR front end).
//!
//! The password is read from the terminal only. It is never accepted as an argument or environment
//! variable, never logged and never written to disk (AGENTS.md, docs/security.md).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use crossbeam_channel::{RecvTimeoutError, Sender};
use pippin_core::session::{Event, EventSink, Session};
use tracing::info;

#[derive(clap::Args)]
pub struct StatsArgs {
    #[command(flatten)]
    pub mac: crate::MacArgs,
    /// Stop after this many seconds; 0 runs until the session ends or Ctrl-C.
    #[arg(long, default_value_t = 60)]
    pub seconds: u64,
    /// Append pippin's per-second metrics (JSON lines) to this file.
    #[arg(long)]
    pub stats_json: Option<PathBuf>,
}

/// Forwards session events to the main loop.
pub struct ChannelSink(pub Sender<Event>);

impl EventSink for ChannelSink {
    fn emit(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

pub fn main(args: StatsArgs) -> Result<()> {
    let (session, rx) = crate::connect(&args.mac, args.stats_json.clone())?;
    let result = run(&session, &rx, args.seconds, &args.mac.session);
    session.shutdown();
    result
}

fn run(session: &Session, rx: &crossbeam_channel::Receiver<Event>, seconds: u64, opts: &crate::SessionArgs)
    -> Result<()> {
    let start = Instant::now();
    let mut tick = Instant::now();
    let mut per_tile: Vec<u32> = Vec::new();
    let mut described: Vec<bool> = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Connected) => {
                info!("connected");
                crate::on_connected(session, opts);
            }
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
