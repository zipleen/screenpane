// SPDX-License-Identifier: AGPL-3.0-or-later
//! Numbers for the stats panel, once per second: pippin's metrics line (network, decoding, audio; written by
//! pippin's stats writer to a file, see `Config::stats_json`), CPU load from `/proc`, and the app's own counts.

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
    pub rtt_ms: f32,
    pub frozen_ms: f32,
    pub audio_pps: f32,
    pub audio_sound_ps: f32,
    /// CPU busy percent: the whole Frame, its busiest fast core, and ScreenPane (100 = one core).
    pub cpu_total: f32,
    pub cpu_fast_max: f32,
    pub cpu_self: f32,
    /// The app: pictures per second of the slowest tile, GPU ms per update.
    pub pictures_min: f32,
    pub gpu_ms: f32,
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
    /// (whole Frame %, busiest fast core %, this process % of one core). NaN on the first call.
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
                (pct(0), fast, (own - prev_own.min(&own)) as f32 / 100.0 / secs * 100.0)
            }
            _ => (f32::NAN, f32::NAN, f32::NAN),
        };
        self.last = Some((stat, own, now));
        out
    }
}

/// Reads the lines pippin appends to its stats file.
pub struct StatsFile {
    path: PathBuf,
    offset: u64,
    partial: String,
}

impl StatsFile {
    pub fn new(path: &Path) -> Self {
        Self { path: path.to_owned(), offset: 0, partial: String::new() }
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

/// The last minute of samples.
#[derive(Default)]
pub struct History {
    pub samples: VecDeque<Sample>,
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

    /// The charts of the panel.
    pub fn charts(&self) -> Vec<Chart> {
        vec![
            Chart { title: "Bandwidth", unit: "Mbps", lines: vec![("", self.series(|s| s.mbps))], min_top: 20.0,
                warn_above: None },
            Chart { title: "Frames per second", unit: "fps", lines: vec![("shown", self.series(|s| s.presented_fps)),
                ("slowest tile", self.series(|s| s.tile_fps_min))], min_top: 60.0, warn_above: None },
            Chart { title: "Decode time per picture", unit: "ms", lines: vec![("avg", self.series(|s| s.decode_avg_ms)),
                ("worst", self.series(|s| s.decode_worst_ms))], min_top: 20.0, warn_above: Some(16.7) },
            Chart { title: "CPU", unit: "%", lines: vec![("Frame", self.series(|s| s.cpu_total)),
                ("busiest fast core", self.series(|s| s.cpu_fast_max)), ("ScreenPane", self.series(|s| s.cpu_self))],
                min_top: 100.0, warn_above: Some(90.0) },
            Chart { title: "Packet loss (worst tile)", unit: "%", lines: vec![("", self.series(|s| s.loss_pct))],
                min_top: 1.0, warn_above: Some(1.0) },
            Chart { title: "Keyframes and resends", unit: "per s", lines: vec![
                ("keyframes", self.series(|s| s.keyframes_ps)), ("resends", self.series(|s| s.nacks_ps))],
                min_top: 2.0, warn_above: None },
            Chart { title: "Round trip / frozen", unit: "ms", lines: vec![("RTT", self.series(|s| s.rtt_ms)),
                ("frozen", self.series(|s| s.frozen_ms))], min_top: 20.0, warn_above: None },
            Chart { title: "Audio", unit: "packets/s", lines: vec![("received", self.series(|s| s.audio_pps)),
                ("with sound", self.series(|s| s.audio_sound_ps))], min_top: 10.0, warn_above: None },
        ]
    }
}

#[cfg(test)]
mod tests {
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
    fn history_keeps_a_minute() {
        let mut h = History::default();
        for i in 0..100 {
            h.push(Sample { mbps: i as f32, ..Default::default() });
        }
        assert_eq!(h.samples.len(), 60);
        assert_eq!(h.charts()[0].lines[0].1.last(), Some(&99.0));
        assert_eq!(h.charts().len(), 8);
    }
}
