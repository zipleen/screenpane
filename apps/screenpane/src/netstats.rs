// SPDX-License-Identifier: AGPL-3.0-or-later
//! Numbers for the stats panel, once per second: pippin's metrics lines (network, decoding, audio; written by
//! pippin's stats writer to a file, see `Config::stats_json`; display 2 has its own file), CPU load from `/proc`,
//! the Wi-Fi link (`iw`, in a thread), packets the Frame dropped (`/proc/net/snmp`), and the app's own counts.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use screenpane_ui::stats::Chart;

/// One second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub mbps: f32,
    pub presented_fps: f32,
    /// Slowest tile's frames per second.
    pub tile_fps_min: f32,
    /// Worst tile's packet loss, percent (after retransmits).
    pub loss_pct: f32,
    pub jitter_ms: f32,
    pub decode_avg_ms: f32,
    pub decode_worst_ms: f32,
    pub keyframes_ps: f32,
    pub nacks_ps: f32,
    /// Resent packets that arrived (after a NACK), per second.
    pub resent_ps: f32,
    /// Display 2 (two screens): bandwidth, worst tile's loss, NACKs and resent packets that arrived.
    pub mbps2: f32,
    pub loss2_pct: f32,
    pub nacks2_ps: f32,
    pub resent2_ps: f32,
    pub keyframes2_ps: f32,
    /// Wi-Fi: signal (dBm), receive link rate (Mbit/s), and packets dropped per second: by the Wi-Fi driver
    /// ("rx drop misc") and by the Frame's UDP sockets (full receive buffer).
    pub wifi_dbm: f32,
    pub wifi_rx_mbit: f32,
    pub wifi_drops_ps: f32,
    pub udp_drops_ps: f32,
    pub rtt_ms: f32,
    pub frozen_ms: f32,
    pub audio_pps: f32,
    pub audio_sound_ps: f32,
    /// CPU busy percent: the whole Frame, its busiest fast core, and ScreenPane. All are shares of
    /// the whole Frame (100 = every core busy), except the busiest core, so one warning line fits all three.
    pub cpu_total: f32,
    pub cpu_fast_max: f32,
    pub cpu_self: f32,
    /// The app: pictures per second of the slowest tile, GPU ms per update.
    pub pictures_min: f32,
    pub gpu_ms: f32,
}

impl Sample {
    /// Every value unknown (NaN): a chart shows a gap where a source said nothing this second.
    pub fn unknown() -> Self {
        let n = f32::NAN;
        Self { mbps: n, presented_fps: n, tile_fps_min: n, loss_pct: n, jitter_ms: n, decode_avg_ms: n,
            decode_worst_ms: n, keyframes_ps: n, nacks_ps: n, resent_ps: n, mbps2: n, loss2_pct: n, nacks2_ps: n,
            resent2_ps: n, keyframes2_ps: n, wifi_dbm: n, wifi_rx_mbit: n, wifi_drops_ps: n, udp_drops_ps: n,
            rtt_ms: n, frozen_ms: n, audio_pps: n, audio_sound_ps: n, cpu_total: n, cpu_fast_max: n, cpu_self: n,
            pictures_min: n, gpu_ms: n }
    }

    /// Takes display 2's network numbers from a sample parsed from display 2's line.
    pub fn set_display2(&mut self, d2: &Sample) {
        self.mbps2 = d2.mbps;
        self.loss2_pct = d2.loss_pct;
        self.nacks2_ps = d2.nacks_ps;
        self.resent2_ps = d2.resent_ps;
        self.keyframes2_ps = d2.keyframes_ps;
    }
}

/// Fills the network, decoding and audio numbers from one pippin metrics line (JSON). False if it does not parse.
pub fn parse_line(line: &str, s: &mut Sample) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return false };
    let f = |k: &str| v.get(k).and_then(serde_json::Value::as_f64).map_or(f32::NAN, |x| x as f32);
    let dt = v.get("dt").and_then(serde_json::Value::as_f64).filter(|d| *d > 0.0).unwrap_or(1.0) as f32;
    s.mbps = f("video_bytes_ps") * 8.0 / 1e6;
    s.presented_fps = f("presented_fps");
    s.decode_avg_ms = f("decode_avg_ms");
    s.decode_worst_ms = f("decode_worst_ms");
    s.rtt_ms = f("rtt_ms");
    s.frozen_ms = f("frozen_ms");
    s.nacks_ps = f("nacks") / dt;
    s.resent_ps = f("nacked_arrived") / dt;
    s.audio_pps = f("audio_pps");
    s.audio_sound_ps = f("audio_sound_ps");
    // Keyframe requests by cause (kf_gap, kf_decode, ...): not the by-kind counts or the suppressed ones.
    s.keyframes_ps = v.as_object().map_or(0.0, |o| o.iter()
        .filter(|(k, _)| k.starts_with("kf_") && !k.starts_with("kf_loss_") && *k != "kf_suppressed")
        .filter_map(|(_, x)| x.as_f64()).sum::<f64>() as f32) / dt;
    let tiles = v.get("tiles").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let tile = |k: &str| -> Vec<f32> {
        tiles.iter().filter_map(|t| t.get(k).and_then(serde_json::Value::as_f64)).map(|x| x as f32).collect()
    };
    s.tile_fps_min = tile("fps").into_iter().fold(f32::NAN, f32::min);
    s.loss_pct = tile("loss_pct").into_iter().fold(f32::NAN, f32::max);
    s.jitter_ms = tile("jitter_ms").into_iter().fold(f32::NAN, f32::max);
    true
}

/// Busy and total jiffies per CPU line of `/proc/stat` ("cpu" first, then "cpu0", "cpu1", ...).
pub fn parse_proc_stat(text: &str) -> Vec<(u64, u64)> {
    text.lines().filter(|l| l.starts_with("cpu")).map(|l| {
        let n: Vec<u64> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        // user nice system idle iowait irq softirq steal: idle and iowait are not busy.
        let total: u64 = n.iter().take(8).sum();
        let idle = n.get(3).copied().unwrap_or(0) + n.get(4).copied().unwrap_or(0);
        (total - idle.min(total), total)
    }).collect()
}

/// CPU load between two calls.
#[derive(Default)]
pub struct Cpu {
    last: Option<CpuReading>,
}

/// Busy and total jiffies per CPU line, this process's clock ticks, and when they were read.
type CpuReading = (Vec<(u64, u64)>, u64, std::time::Instant);

/// The fast cores of the Frame (`screenpane_decode::FRAME_FAST_CPUS`).
const FAST: [usize; 6] = [2, 3, 4, 5, 6, 7];

impl Cpu {
    /// (whole Frame %, busiest fast core %, this process % of the whole Frame). NaN on the first call.
    pub fn sample(&mut self) -> (f32, f32, f32) {
        let stat = std::fs::read_to_string("/proc/stat").map(|t| parse_proc_stat(&t)).unwrap_or_default();
        // utime + stime of this process, in clock ticks (fields 14 and 15 of /proc/self/stat).
        let own = std::fs::read_to_string("/proc/self/stat").ok().and_then(|t| {
            let rest = t.rsplit_once(')')?.1;
            let f: Vec<&str> = rest.split_whitespace().collect();
            Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
        }).unwrap_or(0);
        let now = std::time::Instant::now();
        let out = match &self.last {
            Some((prev, prev_own, at)) if prev.len() == stat.len() && !stat.is_empty() => {
                let pct = |i: usize| {
                    let (b, t) = (stat[i].0 - prev[i].0.min(stat[i].0), stat[i].1 - prev[i].1.min(stat[i].1));
                    if t == 0 { f32::NAN } else { b as f32 * 100.0 / t as f32 }
                };
                let fast = FAST.iter().filter(|&&c| c + 1 < stat.len()).map(|&c| pct(c + 1)).fold(f32::NAN, f32::max);
                // Clock ticks are 100 per second on Linux (USER_HZ).
                let secs = now.duration_since(*at).as_secs_f32().max(1e-3);
                // Divided by the core count, so it shares the scale of the whole-Frame line.
                let cores = (stat.len() - 1).max(1) as f32;
                (pct(0), fast, (own - prev_own.min(&own)) as f32 / 100.0 / secs * 100.0 / cores)
            }
            _ => (f32::NAN, f32::NAN, f32::NAN),
        };
        self.last = Some((stat, own, now));
        out
    }
}

/// Runs `ip` with these arguments; its output, if it worked.
fn ip(args: &[&str]) -> Option<String> {
    let o = std::process::Command::new("ip").args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// SteamOS's USB network (devkit mode, `usb-ncm-dnsmasq@usb0`): the Frame is .233 of a /29 on `usb0`, and the
/// computer on the cable gets .234 (docs/testing.md, "Mac on a USB cable").
pub const USB_INTERFACE: &str = "usb0";

/// The address of the computer on the USB cable, when the Frame's USB network is up.
pub fn usb_mac() -> Option<std::net::Ipv4Addr> {
    let state = std::fs::read_to_string(format!("/sys/class/net/{USB_INTERFACE}/operstate")).ok()?;
    if state.trim() != "up" {
        return None;
    }
    usb_peer(&ip(&["-4", "-o", "addr", "show", "dev", USB_INTERFACE])?)
}

/// From `ip -4 -o addr` output: the peer's address when ours is x.x.x.233/29.
pub fn usb_peer(text: &str) -> Option<std::net::Ipv4Addr> {
    let cidr = text.split_whitespace().skip_while(|w| *w != "inet").nth(1)?;
    let (addr, bits) = cidr.split_once('/')?;
    let a: std::net::Ipv4Addr = addr.parse().ok()?;
    let [x, y, z, 233] = a.octets() else { return None };
    (bits == "29").then_some(std::net::Ipv4Addr::new(x, y, z, 234))
}

/// Whether packets to `host` leave by a wireless interface (`ip route get`); None if unknown.
pub fn reached_by_wifi(host: std::net::Ipv4Addr) -> Option<bool> {
    let dev = route_dev(&ip(&["route", "get", &host.to_string()])?)?;
    Some(Path::new("/sys/class/net").join(dev).join("wireless").exists())
}

/// The `dev` of an `ip route get` line.
pub fn route_dev(text: &str) -> Option<String> {
    text.split_whitespace().skip_while(|w| *w != "dev").nth(1).map(str::to_owned)
}

/// Reads the lines pippin appends to its stats file.
pub struct StatsFile {
    path: PathBuf,
    offset: u64,
    partial: String,
}

impl StatsFile {
    #[cfg(test)]
    pub fn new(path: &Path) -> Self {
        Self { path: path.to_owned(), offset: 0, partial: String::new() }
    }

    /// A reader that skips what is in the file now (a file of an earlier Mac of the same name).
    pub fn from_end(path: &Path) -> Self {
        let offset = std::fs::metadata(path).map_or(0, |m| m.len());
        Self { path: path.to_owned(), offset, partial: String::new() }
    }

    /// The newest complete line written since the last call, if any.
    pub fn newest(&mut self) -> Option<String> {
        let mut f = std::fs::File::open(&self.path).ok()?;
        let len = f.metadata().ok()?.len();
        if len < self.offset {
            self.offset = 0; // the file was replaced
            self.partial.clear();
        }
        f.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut buf = String::new();
        f.read_to_string(&mut buf).ok()?;
        self.offset += buf.len() as u64;
        self.partial.push_str(&buf);
        let end = self.partial.rfind('\n')?;
        let complete = self.partial[..end].to_owned();
        self.partial.drain(..=end);
        complete.lines().last().map(str::to_owned)
    }
}

/// Sum of two counts where NaN (unknown, or no display 2) counts as 0, unless both are NaN.
fn sum(a: f32, b: f32) -> f32 {
    if a.is_nan() && b.is_nan() { f32::NAN } else { a.max(0.0) + b.max(0.0) }
}

/// The Wi-Fi link, from `iw dev <if> link` and `iw dev <if> station dump`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub interface: String,
    pub freq_mhz: f32,
    pub signal_dbm: f32,
    pub rx_mbit: f32,
    pub tx_mbit: f32,
    /// The rx rate's details, as iw prints them (width, MCS, streams).
    pub rx_detail: String,
    /// Counters since the link came up.
    pub rx_drop_misc: u64,
    /// Packets the Wi-Fi link received (all traffic, not only the stream).
    pub rx_packets: u64,
    pub beacon_loss: u64,
    pub tx_retries: u64,
    pub tx_failed: u64,
}

impl Wifi {
    /// "5 GHz", "6 GHz" or "2.4 GHz" from the frequency.
    pub fn band(&self) -> &'static str {
        match self.freq_mhz {
            f if f >= 5925.0 => "6 GHz",
            f if f >= 4900.0 => "5 GHz",
            _ => "2.4 GHz",
        }
    }
}

/// Parses `iw dev <if> link` and `iw dev <if> station dump` output. None if not connected.
pub fn parse_iw(interface: &str, link: &str, station: &str) -> Option<Wifi> {
    if !link.starts_with("Connected to") {
        return None;
    }
    let mut w = Wifi { interface: interface.to_owned(), ..Default::default() };
    let num = |v: &str| v.split_whitespace().next().and_then(|x| x.parse::<f32>().ok()).unwrap_or(f32::NAN);
    for l in link.lines().chain(station.lines()) {
        let Some((k, v)) = l.trim().split_once(':') else { continue };
        let v = v.trim();
        let int = || v.split_whitespace().next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        match k.trim() {
            "freq" => w.freq_mhz = num(v),
            "signal" => w.signal_dbm = num(v),
            "rx bitrate" => {
                w.rx_mbit = num(v);
                w.rx_detail = v.split_once("MBit/s").map_or("", |(_, r)| r.trim()).to_owned();
            }
            "tx bitrate" => w.tx_mbit = num(v),
            "rx drop misc" => w.rx_drop_misc = int(),
            "rx packets" => w.rx_packets = int(),
            "beacon loss" => w.beacon_loss = int(),
            "tx retries" => w.tx_retries = int(),
            "tx failed" => w.tx_failed = int(),
            _ => {}
        }
    }
    Some(w)
}

/// Reads the Wi-Fi link once per second in its own thread (`iw` takes a few ms; not on the render thread).
pub struct WifiWatch {
    latest: std::sync::Arc<std::sync::Mutex<Option<Wifi>>>,
}

impl WifiWatch {
    pub fn start() -> Self {
        let latest = std::sync::Arc::new(std::sync::Mutex::new(None));
        let out = latest.clone();
        let spawned = std::thread::Builder::new().name("wifi-stats".into()).spawn(move || {
            let iw = |args: &[&str]| std::process::Command::new("iw").args(args).output().ok()
                .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
            // Wireless interfaces; the Frame also has an access point interface (wlanap), not connected anywhere.
            let interfaces: Vec<String> = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten()
                .filter(|e| e.path().join("wireless").exists())
                .map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            if interfaces.is_empty() || iw(&["--version"]).is_none() {
                tracing::debug!("Wi-Fi stats: no wireless interface or no iw");
                return;
            }
            loop {
                let found = interfaces.iter().find_map(|i| {
                    let link = iw(&["dev", i, "link"])?;
                    let station = iw(&["dev", i, "station", "dump"]).unwrap_or_default();
                    parse_iw(i, &link, &station)
                });
                if let Ok(mut l) = out.lock() {
                    *l = found;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("Wi-Fi stats: {e}");
        }
        Self { latest }
    }

    pub fn latest(&self) -> Option<Wifi> {
        self.latest.lock().ok().and_then(|l| l.clone())
    }
}

/// UDP receive-buffer errors (`RcvbufErrors` in `/proc/net/snmp`): packets the kernel dropped because a socket's
/// buffer was full.
pub fn udp_rcvbuf_errors(snmp: &str) -> Option<u64> {
    let mut udp = snmp.lines().filter(|l| l.starts_with("Udp:"));
    let (names, values) = (udp.next()?, udp.next()?);
    let i = names.split_whitespace().position(|n| n == "RcvbufErrors")?;
    values.split_whitespace().nth(i)?.parse().ok()
}

/// Turns counters into per-second rates between calls.
#[derive(Default)]
pub struct Rates {
    last: Option<(u64, u64, std::time::Instant)>,
}

impl Rates {
    /// (Wi-Fi driver drops/s, UDP buffer drops/s). NaN when a counter is unknown or on the first call.
    pub fn sample(&mut self, wifi_drops: Option<u64>, udp_drops: Option<u64>) -> (f32, f32) {
        let now = std::time::Instant::now();
        let (w, u) = (wifi_drops.unwrap_or(u64::MAX), udp_drops.unwrap_or(u64::MAX));
        let out = match self.last {
            Some((pw, pu, at)) => {
                let secs = now.duration_since(at).as_secs_f32().max(1e-3);
                let rate = |a: u64, b: u64| if a == u64::MAX || b == u64::MAX || a < b { f32::NAN }
                    else { (a - b) as f32 / secs };
                (rate(w, pw), rate(u, pu))
            }
            None => (f32::NAN, f32::NAN),
        };
        self.last = Some((w, u, now));
        out
    }
}

/// The names of the Macs in the stats panel (one chart line each).
pub const MAC_LABELS: [&str; 4] = ["Mac 1", "Mac 2", "Mac 3", "Mac 4"];

/// The larger of two values; NaN (unknown) loses unless both are NaN.
fn worst(a: f32, b: f32) -> f32 {
    if a.is_nan() { b } else if b.is_nan() { a } else { a.max(b) }
}

/// The last minute of samples.
#[derive(Default)]
pub struct History {
    pub samples: VecDeque<Sample>,
    /// The stream reaches the Mac over a wired link (the USB cable): the Wi-Fi charts say so.
    pub wired: bool,
}

impl History {
    pub fn push(&mut self, s: Sample) {
        self.samples.push_back(s);
        while self.samples.len() > 60 {
            self.samples.pop_front();
        }
    }

    fn series(&self, f: impl Fn(&Sample) -> f32) -> Vec<f32> {
        self.samples.iter().map(f).collect()
    }

    /// The charts of the panel, for a history that holds both the Frame's and the Mac's numbers.
    #[cfg(test)]
    pub fn charts(&self) -> Vec<Chart> {
        Self::charts_multi(self, &[self])
    }

    /// The charts of the panel. `frame` has the Frame's own numbers (CPU, Wi-Fi, drops); `macs` has one history
    /// per Mac with the session numbers (the files pippin writes). With one Mac (or none) each chart has the
    /// lines of that Mac's displays. With more, each session chart has one line per Mac, and the same number of
    /// charts: the lines are the main value of each chart (both displays of a Mac added, the worse one for loss).
    pub fn charts_multi(frame: &History, macs: &[&History]) -> Vec<Chart> {
        let one = macs.first().copied().unwrap_or(frame);
        let multi = macs.len() > 1;
        let each = |f: fn(&Sample) -> f32| -> Vec<(&'static str, Vec<f32>)> {
            macs.iter().enumerate().map(|(i, h)| (MAC_LABELS.get(i).copied().unwrap_or("Mac"), h.series(f))).collect()
        };
        let bandwidth = if multi {
            Chart { title: "Bandwidth", unit: "Mbps", lines: each(|s| sum(s.mbps, s.mbps2)), min_top: 20.0,
                warn_above: None }
        } else {
            Chart { title: "Bandwidth", unit: "Mbps", lines: vec![("display 1", one.series(|s| s.mbps)),
                ("display 2", one.series(|s| s.mbps2))], min_top: 20.0, warn_above: None }
        };
        let fps = if multi {
            Chart { title: "Frames per second (shown)", unit: "fps", lines: each(|s| s.presented_fps),
                min_top: 60.0, warn_above: None }
        } else {
            Chart { title: "Frames per second", unit: "fps", lines: vec![("shown", one.series(|s| s.presented_fps)),
                ("slowest tile", one.series(|s| s.tile_fps_min))], min_top: 60.0, warn_above: None }
        };
        let decode = if multi {
            Chart { title: "Decode time per picture (worst)", unit: "ms", lines: each(|s| s.decode_worst_ms),
                min_top: 20.0, warn_above: Some(16.7) }
        } else {
            Chart { title: "Decode time per picture", unit: "ms", lines: vec![("avg", one.series(|s| s.decode_avg_ms)),
                ("worst", one.series(|s| s.decode_worst_ms))], min_top: 20.0, warn_above: Some(16.7) }
        };
        let loss = if multi {
            Chart { title: "Packet loss (worst tile)", unit: "%", lines: each(|s| worst(s.loss_pct, s.loss2_pct)),
                min_top: 1.0, warn_above: Some(1.0) }
        } else {
            Chart { title: "Packet loss (worst tile)", unit: "%", lines: vec![("display 1", one.series(|s| s.loss_pct)),
                ("display 2", one.series(|s| s.loss2_pct))], min_top: 1.0, warn_above: Some(1.0) }
        };
        let resends = if multi {
            Chart { title: "Resends asked", unit: "per s", lines: each(|s| sum(s.nacks_ps, s.nacks2_ps)),
                min_top: 2.0, warn_above: None }
        } else {
            Chart { title: "Keyframes and resends", unit: "per s", lines: vec![
                ("keyframes", one.series(|s| sum(s.keyframes_ps, s.keyframes2_ps))),
                ("resends asked", one.series(|s| sum(s.nacks_ps, s.nacks2_ps))),
                ("resends arrived", one.series(|s| sum(s.resent_ps, s.resent2_ps)))],
                min_top: 2.0, warn_above: None }
        };
        let rtt = if multi {
            Chart { title: "Frozen time", unit: "ms", lines: each(|s| s.frozen_ms), min_top: 20.0, warn_above: None }
        } else {
            Chart { title: "Round trip / frozen", unit: "ms", lines: vec![("RTT", one.series(|s| s.rtt_ms)),
                ("frozen", one.series(|s| s.frozen_ms))], min_top: 20.0, warn_above: None }
        };
        let audio = if multi {
            Chart { title: "Audio received", unit: "packets/s", lines: each(|s| s.audio_pps), min_top: 10.0,
                warn_above: None }
        } else {
            Chart { title: "Audio", unit: "packets/s", lines: vec![("received", one.series(|s| s.audio_pps)),
                ("with sound", one.series(|s| s.audio_sound_ps))], min_top: 10.0, warn_above: None }
        };
        vec![
            bandwidth,
            fps,
            decode,
            Chart { title: "CPU", unit: "%", lines: vec![("Frame", frame.series(|s| s.cpu_total)),
                ("busiest fast core", frame.series(|s| s.cpu_fast_max)),
                ("ScreenPane (of the Frame)", frame.series(|s| s.cpu_self))],
                min_top: 100.0, warn_above: Some(90.0) },
            loss,
            resends,
            Chart { title: if frame.wired { "Wi-Fi link (not used: Mac on the cable)" } else { "Wi-Fi link (receive)" },
                unit: "Mbit/s", lines: vec![("rate", frame.series(|s| s.wifi_rx_mbit))],
                min_top: 100.0, warn_above: None },
            Chart { title: "Dropped on the Frame", unit: "packets/s", lines: vec![
                (if frame.wired { "Wi-Fi driver (not the stream)" } else { "Wi-Fi driver" },
                    frame.series(|s| s.wifi_drops_ps)), ("UDP buffer full", frame.series(|s| s.udp_drops_ps))],
                min_top: 1.0, warn_above: Some(0.5) },
            rtt,
            audio,
        ]
    }
}

/// The Frame's power, from the kernel's power supply files (`/sys/class/power_supply`). The battery gauge
/// measures current (negative: discharging) and voltage. The USB-C port's `current_now` is the negotiated limit,
/// not a measurement (it stayed at 1670000 for a minute while the battery's current changed, 2026-12-10): so the
/// Frame's own use is known only on battery alone. NaN where unknown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Power {
    /// Watts out of the battery (negative while it charges).
    pub battery_w: f32,
    /// The USB-C port's power limit (watts) while something is plugged in; NaN when nothing is.
    pub usb_w: f32,
    pub battery_pct: f32,
}

impl Power {
    pub fn read() -> Self {
        Self::from_dir(std::path::Path::new("/sys/class/power_supply"))
    }

    /// What the Frame uses: the battery's output, when nothing is plugged into USB-C (else unknown: the port's
    /// input is not measured).
    pub fn total_w(&self) -> f32 {
        if self.usb_w.is_finite() { f32::NAN } else { self.battery_w }
    }

    fn from_dir(dir: &std::path::Path) -> Self {
        let mut out = Self { battery_w: f32::NAN, usb_w: f32::NAN, battery_pct: f32::NAN };
        let num = |d: &std::path::Path, f: &str| std::fs::read_to_string(d.join(f)).ok()
            .and_then(|t| t.trim().parse::<f64>().ok());
        let Ok(entries) = std::fs::read_dir(dir) else { return out };
        let mut supplies: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        supplies.sort();
        for d in supplies {
            let kind = std::fs::read_to_string(d.join("type")).unwrap_or_default();
            // Microamps and microvolts. A battery without current_now (a controller's) is skipped.
            let (Some(ua), Some(uv)) = (num(&d, "current_now"), num(&d, "voltage_now")) else { continue };
            let w = (ua * uv / 1e12) as f32;
            match kind.trim() {
                "Battery" if !out.battery_w.is_finite() => {
                    out.battery_w = -w;
                    out.battery_pct = num(&d, "capacity").map_or(f32::NAN, |c| c as f32);
                }
                "USB" if num(&d, "online") != Some(0.0) => out.usb_w = out.usb_w.max(0.0) + w.abs(),
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn power_from_the_supply_files() {
        use super::Power;
        let dir = std::env::temp_dir().join(format!("screenpane-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |name: &str, files: &[(&str, &str)]| {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                std::fs::write(d.join(f), format!("{v}\n")).unwrap();
            }
        };
        // Values seen on the Frame (2026-12-10): a controller battery without current, the gauge, the port.
        put("hidpp_battery_0", &[("type", "Battery"), ("status", "Discharging")]);
        put("max1720x_bat_7-36", &[("type", "Battery"), ("current_now", "-144375"), ("voltage_now", "7953592"),
            ("capacity", "64")]);
        put("tcpm-source-psy", &[("type", "USB"), ("current_now", "1670000"), ("voltage_now", "12000000")]);
        let p = Power::from_dir(&dir);
        assert!((p.battery_w - 1.148).abs() < 0.01, "{p:?}");
        assert!((p.usb_w - 20.04).abs() < 0.01, "{p:?}");
        assert!(p.total_w().is_nan(), "USB-C input is not measured");
        assert_eq!(p.battery_pct, 64.0);
        std::fs::remove_dir_all(dir.join("tcpm-source-psy")).unwrap();
        assert!((Power::from_dir(&dir).total_w() - 1.148).abs() < 0.01, "battery alone");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(Power::from_dir(&dir).total_w().is_nan());
    }

    #[test]
    fn usb_network() {
        use std::net::Ipv4Addr;
        let line = "30: usb0    inet 10.86.200.233/29 brd 10.86.200.239 scope global usb0\\       valid_lft forever";
        assert_eq!(super::usb_peer(line), Some(Ipv4Addr::new(10, 86, 200, 234)));
        assert_eq!(super::usb_peer("30: usb0    inet 10.86.200.235/29 brd x"), None, "not the Frame's address");
        assert_eq!(super::usb_peer("30: usb0    inet 10.0.0.233/24 brd x"), None, "not SteamOS's /29");
        assert_eq!(super::usb_peer(""), None);
        let route = "10.86.200.234 dev usb0 src 10.86.200.233 uid 1000 \n    cache";
        assert_eq!(super::route_dev(route).as_deref(), Some("usb0"));
        assert_eq!(super::route_dev("192.168.2.185 via 192.168.2.1 dev wlan0 src 192.168.2.99"), Some("wlan0".into()));
    }

    use super::*;

    const LINE: &str = r#"{"t":1.5,"dt":2.0,"canvas":[3840,2160],"video_bytes_ps":2500000.0,
        "tiles":[{"loss_pct":1.00,"loss_pre_pct":3.00,"jitter_ms":2.50,"fps":59.5},{"loss_pct":0.0,"jitter_ms":1.0,"fps":48.0}],
        "nacks":10,"kf_loss_pli":1,"kf_gap":2,"kf_decode":2,"kf_suppressed":7,"frozen_ms":30,"decode_avg_ms":3.0,
        "decode_worst_ms":9.5,"presented_fps":55.0,"audio_pps":50.0,"audio_bytes_ps":100.0,"audio_sound_ps":0.0,"rtt_ms":null}"#;

    #[test]
    fn parses_a_pippin_line() {
        let mut s = Sample::default();
        assert!(parse_line(&LINE.replace('\n', ""), &mut s));
        assert_eq!(s.mbps, 20.0);
        assert_eq!(s.tile_fps_min, 48.0);
        assert_eq!(s.loss_pct, 1.0);
        assert_eq!(s.jitter_ms, 2.5);
        assert_eq!(s.nacks_ps, 5.0, "per second: dt is 2 s");
        assert_eq!(s.keyframes_ps, 2.0, "kf_gap + kf_decode over 2 s; not kf_loss_* or kf_suppressed");
        assert_eq!((s.decode_avg_ms, s.decode_worst_ms, s.presented_fps), (3.0, 9.5, 55.0));
        assert_eq!((s.audio_pps, s.audio_sound_ps), (50.0, 0.0));
        assert!(s.rtt_ms.is_nan(), "null is unknown");
        assert!(!parse_line("not json", &mut s));
    }

    #[test]
    fn cpu_lines() {
        let t = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 10 0 10 70 10 0 0 0\nintr 1 2 3\n";
        assert_eq!(parse_proc_stat(t), vec![(200, 1000), (20, 100)]);
    }

    #[test]
    fn reads_only_new_complete_lines() {
        let dir = std::env::temp_dir().join(format!("screenpane-statsfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stats.jsonl");
        std::fs::write(&path, "one\ntwo\nthr").unwrap();
        let mut f = StatsFile::new(&path);
        assert_eq!(f.newest().as_deref(), Some("two"));
        assert_eq!(f.newest(), None, "nothing new");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(f.newest().as_deref(), Some("three"), "the rest of the partial line");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stats_file_from_end_skips_old_lines() {
        let dir = std::env::temp_dir().join(format!("screenpane-statsfile-end-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stats.jsonl");
        std::fs::write(&path, "old\n").unwrap();
        let mut f = StatsFile::from_end(&path);
        assert_eq!(f.newest(), None, "the old line is skipped");
        std::fs::write(&path, "old\nnew\n").unwrap();
        assert_eq!(f.newest().as_deref(), Some("new"));
        assert_eq!(StatsFile::from_end(&dir.join("none")).newest(), None, "no file yet");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn history_of(mbps: f32, fps: f32) -> History {
        let mut h = History::default();
        h.push(Sample { mbps, presented_fps: fps, mbps2: f32::NAN, ..Sample::unknown() });
        h
    }

    #[test]
    fn one_mac_gives_todays_charts() {
        let mut h = history_of(10.0, 55.0);
        h.push(Sample { cpu_total: 30.0, ..Sample::unknown() });
        let frame_only = History::default();
        let split = History::charts_multi(&frame_only, &[&h]);
        let both = History::charts_multi(&h, &[&h]);
        assert_eq!(format!("{both:?}"), format!("{:?}", h.charts()));
        // The Frame's charts come from `frame`, the session's from the Mac.
        assert_eq!(format!("{:?}", split[0]), format!("{:?}", both[0]));
        assert_eq!(split[3].lines[0].1.len(), 0);
        assert_eq!(format!("{:?}", History::charts_multi(&h, &[])), format!("{:?}", h.charts()), "no Mac");
    }

    #[test]
    fn two_macs_give_one_line_each() {
        let (a, b) = (history_of(10.0, 55.0), history_of(20.0, 30.0));
        let mut frame = History::default();
        frame.push(Sample { cpu_total: 40.0, ..Sample::unknown() });
        let one = History::charts_multi(&frame, &[&a]);
        let two = History::charts_multi(&frame, &[&a, &b]);
        assert_eq!(two.len(), one.len(), "no new charts");
        let bw = &two[0];
        assert_eq!(bw.lines.iter().map(|l| l.0).collect::<Vec<_>>(), ["Mac 1", "Mac 2"]);
        assert_eq!((bw.lines[0].1[0], bw.lines[1].1[0]), (10.0, 20.0), "NaN display 2 counts as 0");
        assert_eq!(two[1].lines[1].1, vec![30.0]);
        // The Frame's charts stay single and the same.
        for k in [3, 6, 7] {
            assert_eq!(format!("{:?}", two[k]), format!("{:?}", one[k]));
        }
        assert_eq!(two[3].lines.len(), 3);
        assert!(two.iter().all(|c| c.lines.len() <= 3));
    }

    #[test]
    fn history_keeps_a_minute() {
        let mut h = History::default();
        for i in 0..100 {
            h.push(Sample { mbps: i as f32, ..Default::default() });
        }
        assert_eq!(h.samples.len(), 60);
        assert_eq!(h.charts()[0].lines[0].1.last(), Some(&99.0));
        assert_eq!(h.charts().len(), 10);
    }

    const LINK: &str = "Connected to 9a:2a:6f:c6:5b:4e (on wlan0)\n\tSSID: home\n\tfreq: 5180.0\n\tsignal: -48 dBm\n\
        \trx bitrate: 720.6 MBit/s 80MHz EHT-MCS 7 EHT-NSS 2 EHT-GI 0\n\ttx bitrate: 864.8 MBit/s 80MHz EHT-MCS 8\n";
    const STATION: &str = "Station 9a:2a:6f:c6:5b:4e (on wlan0)\n\ttx retries:\t3\n\ttx failed:\t1\n\
        \tbeacon loss:\t2\n\trx drop misc:\t845\n\tsignal:  \t-48 [-50, -52] dBm\n";

    #[test]
    fn parses_iw() {
        let w = parse_iw("wlan0", LINK, STATION).unwrap();
        assert_eq!((w.freq_mhz, w.signal_dbm, w.rx_mbit, w.tx_mbit), (5180.0, -48.0, 720.6, 864.8));
        assert_eq!(w.band(), "5 GHz");
        assert_eq!(w.rx_detail, "80MHz EHT-MCS 7 EHT-NSS 2 EHT-GI 0");
        assert_eq!((w.rx_drop_misc, w.beacon_loss, w.tx_retries, w.tx_failed), (845, 2, 3, 1));
        assert_eq!(parse_iw("wlanap", "Not connected.\n", ""), None);
        assert_eq!(Wifi { freq_mhz: 5955.0, ..Default::default() }.band(), "6 GHz");
    }

    #[test]
    fn udp_drops() {
        let snmp = "Udp: InDatagrams NoPorts InErrors OutDatagrams RcvbufErrors SndbufErrors\n\
            Udp: 1574568 40 0 62894 7 0\nUdpLite: InDatagrams NoPorts\nUdpLite: 0 0\n";
        assert_eq!(udp_rcvbuf_errors(snmp), Some(7));
        assert_eq!(udp_rcvbuf_errors("nothing"), None);
    }

    #[test]
    fn display2_and_sums() {
        let mut d2 = Sample::unknown();
        assert!(parse_line(&LINE.replace('\n', ""), &mut d2));
        let mut s = Sample::unknown();
        s.set_display2(&d2);
        assert_eq!((s.mbps2, s.loss2_pct, s.nacks2_ps), (20.0, 1.0, 5.0));
        assert!(s.mbps.is_nan(), "display 1 unknown");
        assert_eq!(sum(f32::NAN, 2.0), 2.0);
        assert!(sum(f32::NAN, f32::NAN).is_nan());
    }
}
