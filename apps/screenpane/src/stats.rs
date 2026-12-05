// SPDX-License-Identifier: AGPL-3.0-or-later
//! `screenpane stats` (milestone M0): connect to a Mac with pippin-core, ask for a virtual display, count the decoded
//! pictures per tile and log them. No picture on screen yet (that is M1, the XR front end).
//!
//! `--second-host` connects to a second Mac at the same time. Both sessions share the media ports, each socket
//! connected to its own Mac: the test for two Macs side by side (`docs/decisions/0011-two-macs.md`).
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
    /// Append pippin's per-second metrics (JSON lines) to this file. The second Mac's go to the same name with
    /// `-2` before the extension.
    #[arg(long)]
    pub stats_json: Option<PathBuf>,
    /// A second Mac at the same time (host name or IPv4 address). It gets the same options as the first.
    #[arg(long)]
    pub second_host: Option<String>,
    /// macOS account on the second Mac. Default: --user.
    #[arg(long, requires = "second_host")]
    pub second_user: Option<String>,
}

/// Forwards session events to the main loop.
pub struct ChannelSink(pub Sender<Event>);

impl EventSink for ChannelSink {
    fn emit(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

pub fn main(args: StatsArgs) -> Result<()> {
    let Some(host) = args.second_host.clone() else {
        let (session, rx) = crate::connect(&args.mac, args.stats_json.clone())?;
        let result = run(&session, &rx, args.seconds, &args.mac.session);
        session.shutdown();
        return result;
    };
    let first = crate::MacArgs { share_ports: true, ..args.mac.clone() };
    let second = crate::MacArgs {
        host,
        user: args.second_user.clone().unwrap_or_else(|| args.mac.user.clone()),
        ..first.clone()
    };
    // Both passwords first, so that the logs of the first session do not hide the second prompt.
    let first_cfg = crate::session_config(&first, args.stats_json.clone())?;
    let second_cfg = crate::session_config(&second, args.stats_json.as_deref().map(second_path))?;
    if first_cfg.0.host == second_cfg.0.host {
        bail!("both Macs have the address {}: the shared media ports need two addresses", first_cfg.0.host);
    }
    let macs = [(1, &first, first_cfg), (2, &second, second_cfg)];
    let results: Vec<Result<()>> = std::thread::scope(|scope| {
        let handles: Vec<_> = macs
            .into_iter()
            .map(|(n, mac, (cfg, request))| {
                info!("Mac {n}: {} ({})", mac.host, cfg.host);
                let (session, rx) = crate::start_session(cfg, request, 1);
                let seconds = args.seconds;
                scope.spawn(move || {
                    let _span = tracing::info_span!("mac", n).entered();
                    let result = run(&session, &rx, seconds, &mac.session);
                    session.shutdown();
                    result
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| bail!("thread panicked"))).collect()
    });
    for (n, r) in results.iter().enumerate() {
        match r {
            Ok(()) => info!("Mac {}: ok", n + 1),
            Err(e) => tracing::error!("Mac {}: {e:#}", n + 1),
        }
    }
    results.into_iter().collect()
}

/// `stats.jsonl` -> `stats-2.jsonl`.
fn second_path(p: &std::path::Path) -> PathBuf {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match p.extension() {
        Some(ext) => format!("{stem}-2.{}", ext.to_string_lossy()),
        None => format!("{stem}-2"),
    };
    p.with_file_name(name)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_stats_file_gets_a_suffix() {
        assert_eq!(second_path(std::path::Path::new("a/stats.jsonl")), PathBuf::from("a/stats-2.jsonl"));
        assert_eq!(second_path(std::path::Path::new("stats")), PathBuf::from("stats-2"));
    }
}
