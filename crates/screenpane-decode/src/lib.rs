// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-decode: hands decoded tiles to the renderer, pins threads to the Frame's fast cores, and plays test
//! clips through pippin's decoder so the whole pipeline can be tested without a Mac (and without a password).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use pippin_core::video::decoder::{Decoder, DecoderKind, DecoderOptions, Picture};
use tracing::{info, warn};

/// Fast cores on the Steam Frame: cpu2-6 are Cortex-A720, cpu7 is the prime core; cpu0-1 are the slow A520
/// (`cpu_capacity`, measured 2026-11-22, docs/spikes/decoder-spike.md).
pub const FRAME_FAST_CPUS: [usize; 6] = [2, 3, 4, 5, 6, 7];

/// Pins the calling thread (and threads it creates later, such as libavcodec's slice threads) to `cpus`.
/// Does nothing outside Linux.
pub fn pin_current_thread(cpus: &[usize]) -> Result<()> {
    #[cfg(target_os = "linux")]
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for &c in cpus {
            libc::CPU_SET(c, &mut set);
        }
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| format!("pinning to cpus {cpus:?}"));
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cpus;
    Ok(())
}

/// Latest decoded picture per tile, plus the canvas size. Writers: decoder threads; reader: the render loop.
#[derive(Default)]
pub struct TileStore {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    slots: Vec<Option<Picture>>,
    canvas: Option<(u32, u32)>,
    /// Pictures put since the last `take`, per tile.
    counts: Vec<u32>,
}

impl TileStore {
    pub fn put(&self, tile: usize, pic: Picture) {
        let mut g = self.inner.lock();
        if g.slots.len() <= tile {
            g.slots.resize_with(tile + 1, || None);
            g.counts.resize(tile + 1, 0);
        }
        g.slots[tile] = Some(pic);
        g.counts[tile] += 1;
    }

    /// Puts the pictures of one host frame together, so the renderer never mixes tiles of two frames.
    pub fn put_frame(&self, pics: Vec<(usize, Picture)>) {
        let mut g = self.inner.lock();
        for (tile, pic) in pics {
            if g.slots.len() <= tile {
                g.slots.resize_with(tile + 1, || None);
                g.counts.resize(tile + 1, 0);
            }
            g.slots[tile] = Some(pic);
            g.counts[tile] += 1;
        }
    }

    pub fn set_canvas(&self, width: u32, height: u32) {
        self.inner.lock().canvas = Some((width, height));
    }

    pub fn canvas(&self) -> Option<(u32, u32)> {
        self.inner.lock().canvas
    }

    /// Takes the pending pictures (newest per tile).
    pub fn take(&self) -> Vec<(usize, Picture)> {
        let mut g = self.inner.lock();
        g.slots.iter_mut().enumerate().filter_map(|(i, s)| s.take().map(|p| (i, p))).collect()
    }

    /// Pictures put per tile since the last call (for per-second logging).
    pub fn take_counts(&self) -> Vec<u32> {
        let mut g = self.inner.lock();
        let c = g.counts.clone();
        g.counts.iter_mut().for_each(|n| *n = 0);
        c
    }
}

/// Decode times in milliseconds, per tile, since the last `take`.
#[derive(Default)]
pub struct DecodeTimes {
    ms: Mutex<Vec<Vec<f32>>>,
}

/// p50 / p95 / max of one tile's decode times.
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary {
    pub n: usize,
    pub p50: f32,
    pub p95: f32,
    pub max: f32,
}

impl DecodeTimes {
    pub fn add(&self, tile: usize, ms: f32) {
        let mut g = self.ms.lock();
        if g.len() <= tile {
            g.resize_with(tile + 1, Vec::new);
        }
        g[tile].push(ms);
    }

    pub fn take(&self) -> Vec<Summary> {
        let mut g = self.ms.lock();
        g.iter_mut()
            .map(|v| {
                let mut v = std::mem::take(v);
                if v.is_empty() {
                    return Summary::default();
                }
                v.sort_by(f32::total_cmp);
                let at = |q: f32| v[((v.len() as f32 * q) as usize).min(v.len() - 1)];
                Summary { n: v.len(), p50: at(0.5), p95: at(0.95), max: *v.last().unwrap() }
            })
            .collect()
    }
}

/// Plays one Annex B file per tile in a loop, at `fps`, each on its own thread and core: like Apple's tiled
/// stream, decoded in parallel. The tiles of frame n are published together (like pippin's `sync_tiles`).
pub struct ClipPlayer {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

pub struct ClipOptions {
    /// One Annex B (`.hevc`) file per tile, top to bottom.
    pub files: Vec<PathBuf>,
    pub fps: f64,
    /// libavcodec threads per tile decoder.
    pub threads_per_tile: u32,
    /// CPUs for each tile's thread (empty: no pinning).
    pub cpus: Vec<Vec<usize>>,
}

impl ClipPlayer {
    pub fn start(opts: ClipOptions, store: Arc<TileStore>, times: Arc<DecodeTimes>) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let start = Instant::now();
        let tiles = opts.files.len();
        let assembly = Arc::new(Mutex::new(Assembly::default()));
        let mut threads = Vec::new();
        for (tile, file) in opts.files.iter().enumerate() {
            let data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
            let aus = access_units(&data);
            if aus.is_empty() {
                anyhow::bail!("{}: no access units (is it an Annex B .hevc file?)", file.display());
            }
            info!("tile {tile}: {} ({} access units)", file.display(), aus.len());
            let cpus = opts.cpus.get(tile).cloned().unwrap_or_default();
            let (store, times, stop, assembly) = (store.clone(), times.clone(), stop.clone(), assembly.clone());
            let (fps, threads_per_tile) = (opts.fps, opts.threads_per_tile);
            threads.push(std::thread::Builder::new().name(format!("clip-{tile}")).spawn(move || {
                if !cpus.is_empty()
                    && let Err(e) = pin_current_thread(&cpus)
                {
                    warn!("tile {tile}: {e:#}");
                }
                let mut dec = match Decoder::new(&DecoderOptions {
                    kind: DecoderKind::Software, threads: threads_per_tile, vaapi_device: None }) {
                    Ok(d) => d,
                    Err(e) => return warn!("tile {tile}: decoder: {e:#}"),
                };
                let period = Duration::from_secs_f64(1.0 / fps);
                let mut n: u64 = 0;
                while !stop.load(Ordering::Relaxed) {
                    let due = start + period * n as u32;
                    if let Some(wait) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                    let au = &aus[(n as usize) % aus.len()];
                    let t0 = Instant::now();
                    let ok = dec.decode(au, n as i64, &mut |pic| {
                        let frame = pic.pts as u64;
                        if let Some(done) = assembly.lock().add(frame, tile, tiles, pic) {
                            store.put_frame(done);
                        }
                    });
                    times.add(tile, t0.elapsed().as_secs_f32() * 1000.0);
                    if !ok {
                        warn!("tile {tile}: decoder rejected access unit {n}");
                    }
                    n += 1;
                }
            })?);
        }
        Ok(Self { stop, threads })
    }
}

/// Collects the tiles of each frame number until all are there.
#[derive(Default)]
struct Assembly {
    frames: std::collections::BTreeMap<u64, Vec<(usize, Picture)>>,
}

impl Assembly {
    fn add(&mut self, frame: u64, tile: usize, tiles: usize, pic: Picture) -> Option<Vec<(usize, Picture)>> {
        let set = self.frames.entry(frame).or_default();
        set.push((tile, pic));
        if set.len() < tiles {
            // Drop frames that can no longer complete (a tile skipped them), to bound memory.
            while self.frames.len() > 8 {
                self.frames.pop_first();
            }
            return None;
        }
        let done = self.frames.remove(&frame);
        // Older incomplete frames are stale now.
        self.frames.retain(|&f, _| f > frame);
        done
    }
}

impl Drop for ClipPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Splits an Annex B HEVC stream into access units: a new one starts at a slice with
/// `first_slice_segment_in_pic_flag`, or at a parameter set (VPS/SPS/PPS/AUD/SEI, types 32-40) after slices.
/// Same rule as the test helper in pippin's `video/decoder.rs`.
pub fn access_units(data: &[u8]) -> Vec<Vec<u8>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut aus = Vec::new();
    let mut cur = Vec::new();
    let mut cur_has_slice = false;
    for (k, &s) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(data.len(), |&n| n - 3);
        while end > s && data[end - 1] == 0 {
            end -= 1;
        }
        let nal = &data[s..end];
        if nal.is_empty() {
            continue;
        }
        let t = (nal[0] >> 1) & 0x3f;
        let first_slice = t <= 31 && nal.len() > 2 && nal[2] & 0x80 != 0;
        if cur_has_slice && (first_slice || (32..=40).contains(&t)) {
            aus.push(std::mem::take(&mut cur));
            cur_has_slice = false;
        }
        cur.extend_from_slice(&[0, 0, 0, 1]);
        cur.extend_from_slice(nal);
        cur_has_slice |= t <= 31;
    }
    if !cur.is_empty() {
        aus.push(cur);
    }
    aus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_first_slice_and_parameter_sets() {
        // VPS(32) SPS(33) PPS(34) IDR slice(19, first) | TRAIL slice(1, first) | TRAIL slice(1, not first)
        let mut s = Vec::new();
        for nal in [&[0x40u8, 1][..], &[0x42, 1], &[0x44, 1], &[0x26, 1, 0x80], &[0x02, 1, 0x80], &[0x02, 1, 0x40]] {
            s.extend_from_slice(&[0, 0, 0, 1]);
            s.extend_from_slice(nal);
        }
        let aus = access_units(&s);
        assert_eq!(aus.len(), 2);
        assert_eq!(aus[0].len(), 4 * 4 + 2 + 2 + 2 + 3);
        assert_eq!(aus[1].len(), 2 * 4 + 3 + 3);
    }
}
