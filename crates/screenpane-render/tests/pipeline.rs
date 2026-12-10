// SPDX-License-Identifier: AGPL-3.0-or-later
//! Regression tests for the picture pipeline: decode the committed test streams (`fixtures/tiles-1080p`, made by
//! `tools/make-fixtures.sh`) with pippin's decoder, convert them on the CPU and on the GPU, and check the known
//! pattern. If these pass, the main feature (tiles in, one RGB canvas out) still works.
//!
//! GPU: uses `Headless` (the real GPU on the Frame, lavapipe in the build container). With no Vulkan device the
//! GPU test prints a message and passes, unless `SCREENPANE_REQUIRE_GPU=1`.
//!
//! Fixture pattern (keep in step with `tools/make-fixtures.sh`): 4 tiles of 1920x272, 8 frames. Tile k has one
//! colour (`COLOURS[k]`), a white 64x64 square at x = 220 + 120 f, y = 100 in frame f, and a black 32x32
//! square at (1800, 40).

use std::path::PathBuf;

use pippin_core::video::decoder::{Decoder, DecoderKind, DecoderOptions, Layout, Picture};
use screenpane_render::cpu::tile_to_rgba;
use screenpane_render::headless::Headless;
use screenpane_render::{CanvasLayout, Column, Converter, PlaneData};

const TILES: usize = 4;
const FRAMES: usize = 8;
const WIDTH: u32 = 1920;
const TILE_HEIGHT: u32 = 272;
/// Apple's 1080p canvas: 4 tiles of 272 rows, 1080 visible.
const HEIGHT: u32 = 1080;
const COLOURS: [[u8; 3]; TILES] = [[0xC8, 0x28, 0x28], [0x28, 0xA0, 0x3C], [0x28, 0x46, 0xC8], [0xDC, 0xC8, 0x3C]];
/// Allowed difference to the fixture colours (x265 at crf 2 is not lossless).
const COLOUR_TOLERANCE: u8 = 4;
/// Allowed difference between the GPU and the CPU reference.
const GPU_TOLERANCE: u8 = 2;

fn fixture(tile: usize) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/tiles-1080p/band{tile}.hevc"))
}

/// Decodes one fixture tile; returns its pictures in order.
fn decode_tile(tile: usize) -> Vec<Picture> {
    let path = fixture(tile);
    let data = std::fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let aus = screenpane_decode::access_units(&data);
    assert_eq!(aus.len(), FRAMES, "{}: access units", path.display());
    // One thread: no frame threading, so every access unit gives its picture at once (no flush needed).
    let mut dec = Decoder::new(&DecoderOptions { kind: DecoderKind::Software, threads: 1, vaapi_device: None })
        .expect("software HEVC decoder");
    let mut pics = Vec::new();
    for (n, au) in aus.iter().enumerate() {
        assert!(dec.decode(au, n as i64, &mut |p| pics.push(p)), "tile {tile}: decoder rejected access unit {n}");
    }
    pics
}

fn planes(pic: &Picture) -> [PlaneData<'_>; 3] {
    [0, 1, 2].map(|i| {
        let p = pic.plane(i);
        PlaneData { data: p.data, stride: p.stride as usize, width: p.width, height: p.height }
    })
}

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= tolerance)
}

/// x of the white square's left edge in frame `f`.
fn square_x(f: usize) -> u32 {
    220 + 120 * f as u32
}

#[test]
fn every_fixture_tile_decodes_to_planar_444() {
    for tile in 0..TILES {
        let pics = decode_tile(tile);
        assert_eq!(pics.len(), FRAMES, "tile {tile}: pictures");
        for (f, p) in pics.iter().enumerate() {
            assert_eq!(p.pts, f as i64, "tile {tile}: picture order");
            assert_eq!((p.width, p.height), (WIDTH, TILE_HEIGHT), "tile {tile} frame {f}: size");
            assert_eq!(p.layout, Layout::Planar, "tile {tile} frame {f}: layout");
            assert_eq!((p.chroma_width, p.chroma_height), (WIDTH, TILE_HEIGHT), "tile {tile} frame {f}: 4:4:4");
            assert!(!p.damaged, "tile {tile} frame {f}: damaged");
        }
    }
}

#[test]
fn cpu_conversion_shows_the_pattern() {
    for (tile, &colour) in COLOURS.iter().enumerate() {
        let pics = decode_tile(tile);
        for (f, pic) in pics.iter().enumerate() {
            let rgba = tile_to_rgba(&planes(pic));
            let at = |x, y| pixel(&rgba, WIDTH, x, y);
            for (x, y) in [(10, 10), (WIDTH - 10, TILE_HEIGHT - 10), (square_x(f) - 8, 132)] {
                assert!(near(at(x, y), colour, COLOUR_TOLERANCE),
                    "tile {tile} frame {f}: ({x}, {y}) is {:?}, expected {colour:?}", at(x, y));
            }
            let (x, y) = (square_x(f) + 32, 132);
            assert!(near(at(x, y), [255; 3], COLOUR_TOLERANCE),
                "tile {tile} frame {f}: white square not at x = {}: ({x}, {y}) is {:?}", square_x(f), at(x, y));
            assert!(near(at(1816, 56), [0; 3], COLOUR_TOLERANCE), "tile {tile} frame {f}: black square {:?}",
                at(1816, 56));
        }
    }
}

#[test]
fn gpu_conversion_matches_cpu_reference() {
    let gpu = match Headless::new() {
        Ok(g) => g,
        Err(e) if std::env::var("SCREENPANE_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("SKIPPED: no Vulkan device ({e:#}); set SCREENPANE_REQUIRE_GPU=1 to fail instead");
            return;
        }
        Err(e) => panic!("no Vulkan device: {e:#}"),
    };
    eprintln!("Vulkan device: {}", gpu.device_name);
    let layout = CanvasLayout::uniform(WIDTH, TILE_HEIGHT, TILES as u32, HEIGHT, 1);
    let target = gpu.target(WIDTH, HEIGHT).expect("target image");
    let mut conv = Converter::new(&gpu.vk, layout).expect("converter");
    let tiles: Vec<Vec<Picture>> = (0..TILES).map(decode_tile).collect();

    // Two frames, so the second submit takes the "not fresh" path (layouts from the previous update).
    for f in [3, 6] {
        conv.wait_idle().unwrap();
        let mut expected = Vec::with_capacity((WIDTH * TILE_HEIGHT) as usize * 4 * TILES);
        for (t, pics) in tiles.iter().enumerate() {
            let p = planes(&pics[f]);
            expected.extend(tile_to_rgba(&p));
            conv.put_tile(t as u32, p).unwrap();
        }
        expected.truncate((WIDTH * HEIGHT * 4) as usize);
        conv.submit(target.image(), false).unwrap();
        let got = conv.read_rgba().unwrap();
        assert_eq!(got.len(), expected.len());

        let mut worst = (0u8, 0usize);
        for (i, (&g, &e)) in got.iter().zip(&expected).enumerate() {
            let d = g.abs_diff(e);
            if d > worst.0 {
                worst = (d, i);
            }
        }
        let (d, i) = worst;
        let (x, y) = ((i / 4) as u32 % WIDTH, (i / 4) as u32 / WIDTH);
        assert!(d <= GPU_TOLERANCE, "frame {f}: GPU differs from CPU by {d} at ({x}, {y}), channel {}", i % 4);
        // Sanity: the white square of tile 2 is where the CPU test expects it.
        assert!(near(pixel(&got, WIDTH, square_x(f) + 32, 2 * TILE_HEIGHT + 132), [255; 3], COLOUR_TOLERANCE));
        if let Some(ms) = conv.take_gpu_ms() {
            eprintln!("frame {f}: GPU {ms:.2} ms");
        }
    }
    drop(conv);
    drop(target);
}

/// Two Mac displays: two columns of tiles side by side (tiles 0-3 display 1, 4-7 display 2). Display 1 shows
/// frame 3 of the fixtures, display 2 frame 6; each half of the canvas must match the CPU reference of its frame.
#[test]
fn gpu_two_columns_side_by_side() {
    let gpu = match Headless::new() {
        Ok(g) => g,
        Err(e) if std::env::var("SCREENPANE_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("SKIPPED: no Vulkan device ({e:#}); set SCREENPANE_REQUIRE_GPU=1 to fail instead");
            return;
        }
        Err(e) => panic!("no Vulkan device: {e:#}"),
    };
    let layout = CanvasLayout::uniform(WIDTH, TILE_HEIGHT, 2 * TILES as u32, HEIGHT, 2);
    assert_eq!(layout.canvas_width(), 2 * WIDTH);
    let target = gpu.target(2 * WIDTH, HEIGHT).expect("target image");
    let mut conv = Converter::new(&gpu.vk, layout).expect("converter");
    let tiles: Vec<Vec<Picture>> = (0..TILES).map(decode_tile).collect();
    let frames = [3, 6];
    // CPU reference per display: its tiles stacked, cut to the visible height.
    let expected: Vec<Vec<u8>> = frames.iter().map(|&f| {
        let mut e: Vec<u8> = tiles.iter().flat_map(|pics| tile_to_rgba(&planes(&pics[f]))).collect();
        e.truncate((WIDTH * HEIGHT * 4) as usize);
        e
    }).collect();
    conv.wait_idle().unwrap();
    for (d, &f) in frames.iter().enumerate() {
        for (t, pics) in tiles.iter().enumerate() {
            conv.put_tile((d * TILES + t) as u32, planes(&pics[f])).unwrap();
        }
    }
    conv.submit(target.image(), false).unwrap();
    let got = conv.read_rgba().unwrap();
    assert_eq!(got.len(), (2 * WIDTH * HEIGHT * 4) as usize);
    for (d, want) in expected.iter().enumerate() {
        for y in 0..HEIGHT {
            let row = &got[((y * 2 * WIDTH + d as u32 * WIDTH) * 4) as usize..][..(WIDTH * 4) as usize];
            let ref_row = &want[(y * WIDTH * 4) as usize..][..(WIDTH * 4) as usize];
            if let Some(i) = row.iter().zip(ref_row).position(|(&g, &e)| g.abs_diff(e) > GPU_TOLERANCE) {
                panic!("display {}: GPU differs from CPU at ({}, {y})", d + 1, i / 4);
            }
        }
        // The white square of tile 2 is in the frame of that display.
        let x = d as u32 * WIDTH + square_x(frames[d]) + 32;
        assert!(near(pixel(&got, 2 * WIDTH, x, 2 * TILE_HEIGHT + 132), [255; 3], COLOUR_TOLERANCE),
            "display {}: white square", d + 1);
    }
}

/// Only changed tiles are converted and copied, and a swapchain has several images: each image must still end
/// up with every tile's newest picture. Two targets stand for two swapchain images, used in turn.
#[test]
fn gpu_partial_updates_reach_every_target() {
    let gpu = match Headless::new() {
        Ok(g) => g,
        Err(e) if std::env::var("SCREENPANE_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("SKIPPED: no Vulkan device ({e:#}); set SCREENPANE_REQUIRE_GPU=1 to fail instead");
            return;
        }
        Err(e) => panic!("no Vulkan device: {e:#}"),
    };
    let layout = CanvasLayout::uniform(WIDTH, TILE_HEIGHT, TILES as u32, HEIGHT, 1);
    let a = gpu.target(WIDTH, HEIGHT).expect("target image");
    let b = gpu.target(WIDTH, HEIGHT).expect("target image");
    let mut conv = Converter::new(&gpu.vk, layout).expect("converter");
    let tiles: Vec<Vec<Picture>> = (0..TILES).map(decode_tile).collect();
    // The picture each tile shows after each step.
    let mut shown = [3usize; TILES];
    // 1. Every tile, frame 3, into A.
    conv.wait_idle().unwrap();
    for (t, pics) in tiles.iter().enumerate() {
        conv.put_tile(t as u32, planes(&pics[3])).unwrap();
    }
    conv.submit(a.image(), false).unwrap();
    // 2. Tile 1 changes, into B (B was never written: it gets every tile).
    conv.wait_idle().unwrap();
    conv.put_tile(1, planes(&tiles[1][6])).unwrap();
    shown[1] = 6;
    conv.submit(b.image(), false).unwrap();
    // 3. Tile 3 (partly padding rows) changes, into A: A must get tile 1 too.
    conv.wait_idle().unwrap();
    conv.put_tile(3, planes(&tiles[3][6])).unwrap();
    shown[3] = 6;
    conv.submit(a.image(), false).unwrap();
    conv.wait_idle().unwrap();

    let expect = |shown: &[usize; TILES]| -> Vec<u8> {
        let mut e: Vec<u8> = tiles.iter().zip(shown).flat_map(|(pics, &f)| tile_to_rgba(&planes(&pics[f]))).collect();
        e.truncate((WIDTH * HEIGHT * 4) as usize);
        e
    };
    let mut before = shown;
    before[3] = 3;
    for (name, img, want) in [("A", &a, expect(&shown)), ("B", &b, expect(&before))] {
        let got = img.read(WIDTH, HEIGHT).unwrap();
        if let Some(i) = got.iter().zip(&want).position(|(&g, &e)| g.abs_diff(e) > GPU_TOLERANCE) {
            let (x, y) = ((i / 4) as u32 % WIDTH, (i / 4) as u32 / WIDTH);
            panic!("target {name}: differs from the CPU reference at ({x}, {y}), tile {}", y / TILE_HEIGHT);
        }
    }
}

/// Two Mac displays of different sizes (the user picked another mode for one of them): columns of different
/// widths, tile heights and visible heights. Synthetic planes (every tile its own pattern); each column's visible
/// part must match the CPU reference, at the right place in the canvas.
#[test]
fn gpu_columns_of_different_sizes() {
    let gpu = match Headless::new() {
        Ok(g) => g,
        Err(e) if std::env::var("SCREENPANE_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("SKIPPED: no Vulkan device ({e:#}); set SCREENPANE_REQUIRE_GPU=1 to fail instead");
            return;
        }
        Err(e) => panic!("no Vulkan device: {e:#}"),
    };
    let cols = [Column { width: 96, tile_height: 48, tiles: 2, height: 90 },
        Column { width: 160, tile_height: 64, tiles: 2, height: 128 }];
    let layout = CanvasLayout::new(&cols).expect("layout");
    assert_eq!((layout.canvas_width(), layout.height(), layout.tiles()), (256, 128, 4));
    assert_eq!(layout.column_rect(1), Some((96, 0, 160, 128)));
    let target = gpu.target(256, 128).expect("target image");
    let mut conv = Converter::new(&gpu.vk, layout).expect("converter");
    // Tile k: Y a gradient, Cb and Cr a colour of its own.
    let tile = |k: usize, w: u32, h: u32| -> [Vec<u8>; 3] {
        let y: Vec<u8> = (0..w * h).map(|i| ((i % w) * 255 / w) as u8 ^ (k as u8 * 40)).collect();
        [y, vec![(60 + 50 * k) as u8; (w * h) as usize], vec![(200 - 40 * k) as u8; (w * h) as usize]]
    };
    let mut data = Vec::new();
    for c in &cols {
        for _ in 0..c.tiles {
            data.push((tile(data.len(), c.width, c.tile_height), c.width, c.tile_height));
        }
    }

    conv.wait_idle().unwrap();
    for (t, d) in data.iter().enumerate() {
        conv.put_tile(t as u32, as_planes(d)).unwrap();
    }
    assert!(conv.put_tile(0, as_planes(&data[2])).is_err(), "a tile of the other column's size is refused");
    conv.submit(target.image(), false).unwrap();
    let got = conv.read_rgba().unwrap();
    let mut t = 0;
    for (i, c) in cols.iter().enumerate() {
        let (x0, _, _, _) = layout.column_rect(i).unwrap();
        for row in 0..c.tiles {
            let want = tile_to_rgba(&as_planes(&data[t]));
            for y in 0..c.tile_height.min(c.height.saturating_sub(row * c.tile_height)) {
                let cy = row * c.tile_height + y;
                let g = &got[((cy * 256 + x0) * 4) as usize..][..(c.width * 4) as usize];
                let w = &want[(y * c.width * 4) as usize..][..(c.width * 4) as usize];
                if let Some(px) = g.iter().zip(w).position(|(&a, &b)| a.abs_diff(b) > GPU_TOLERANCE) {
                    panic!("column {i} tile {row}: differs at ({}, {cy})", x0 + px as u32 / 4);
                }
            }
            t += 1;
        }
    }
}

/// One image per Mac display (`submit_columns`): each image gets its own column at (0, 0), and only a column
/// whose tiles changed is reported (and written) again.
#[test]
fn gpu_one_image_per_column() {
    let gpu = match Headless::new() {
        Ok(g) => g,
        Err(e) if std::env::var("SCREENPANE_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("SKIPPED: no Vulkan device ({e:#}); set SCREENPANE_REQUIRE_GPU=1 to fail instead");
            return;
        }
        Err(e) => panic!("no Vulkan device: {e:#}"),
    };
    let cols = [Column { width: 96, tile_height: 48, tiles: 2, height: 90 },
        Column { width: 160, tile_height: 64, tiles: 2, height: 128 }];
    let layout = CanvasLayout::new(&cols).expect("layout");
    let images = [gpu.target(96, 90).expect("target"), gpu.target(160, 128).expect("target")];
    let targets = [images[0].image(), images[1].image()];
    let mut conv = Converter::new(&gpu.vk, layout).expect("converter");
    let tile = |k: usize, w: u32, h: u32| -> [Vec<u8>; 3] {
        let y: Vec<u8> = (0..w * h).map(|i| ((i % w) * 255 / w) as u8 ^ (k as u8 * 40)).collect();
        [y, vec![(60 + 50 * k) as u8; (w * h) as usize], vec![(200 - 40 * k) as u8; (w * h) as usize]]
    };
    let mut data = Vec::new();
    for c in &cols {
        for _ in 0..c.tiles {
            data.push((tile(data.len(), c.width, c.tile_height), c.width, c.tile_height));
        }
    }
    conv.wait_idle().unwrap();
    for (t, d) in data.iter().enumerate() {
        conv.put_tile(t as u32, as_planes(d)).unwrap();
    }
    let final_layout = ash::vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL; // what `TargetImage::read` expects
    assert_eq!(conv.submit_columns(&targets, final_layout).unwrap(), vec![true, true]);
    // Tile 3 (column 1) changes: only column 1 is written.
    conv.wait_idle().unwrap();
    data[3] = (tile(7, 160, 64), 160, 64);
    conv.put_tile(3, as_planes(&data[3])).unwrap();
    assert_eq!(conv.submit_columns(&targets, final_layout).unwrap(), vec![false, true]);
    // Nothing changes: nothing is written.
    conv.wait_idle().unwrap();
    assert_eq!(conv.submit_columns(&targets, final_layout).unwrap(), vec![false, false]);
    assert!(conv.submit_columns(&targets[..1], final_layout).is_err(), "one image per column");
    conv.wait_idle().unwrap();
    let mut t = 0;
    for (i, c) in cols.iter().enumerate() {
        let got = images[i].read(c.width, c.height).unwrap();
        for row in 0..c.tiles {
            let want = tile_to_rgba(&as_planes(&data[t]));
            for y in 0..c.tile_height.min(c.height.saturating_sub(row * c.tile_height)) {
                let cy = row * c.tile_height + y;
                let g = &got[(cy * c.width * 4) as usize..][..(c.width * 4) as usize];
                let w = &want[(y * c.width * 4) as usize..][..(c.width * 4) as usize];
                if let Some(px) = g.iter().zip(w).position(|(&a, &b)| a.abs_diff(b) > GPU_TOLERANCE) {
                    panic!("column {i} tile {row}: differs at ({}, {cy})", px as u32 / 4);
                }
            }
            t += 1;
        }
    }
}

fn as_planes((p, w, h): &([Vec<u8>; 3], u32, u32)) -> [PlaneData<'_>; 3] {
    [0, 1, 2].map(|i| PlaneData { data: &p[i], stride: *w as usize, width: *w, height: *h })
}

/// Replays a local recording of a real Apple stream: `tests/recordings/<name>.hevc` (pippin's `PIPPIN_DUMP_HEVC`
/// output) with `<name>.idx` next to it (one line per access unit: `tile offset length time_us`; needs the
/// upstream patch in `docs/upstream/`). Recordings are private screen content: never commit them.
/// Run on the Frame: `cargo test -p screenpane-render --test pipeline -- --ignored`.
#[test]
#[ignore = "needs a local recording in tests/recordings/"]
fn replays_local_recordings() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/recordings");
    let mut found = 0;
    for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "hevc") {
            continue;
        }
        let index = std::fs::read_to_string(path.with_extension("idx"))
            .unwrap_or_else(|e| panic!("{}: no index file: {e}", path.display()));
        let data = std::fs::read(&path).unwrap();
        // One decoder for all tiles, one access unit at a time, as pippin does (session/media.rs).
        let mut dec = Decoder::new(&DecoderOptions { kind: DecoderKind::Software, threads: 4, vaapi_device: None })
            .expect("software HEVC decoder");
        let (mut units, mut pictures, mut damaged) = (0, 0, 0);
        let mut size: Option<(u32, u32)> = None;
        for (line_no, line) in index.lines().enumerate() {
            let f: Vec<u64> = line.split_whitespace().map(|v| v.parse().expect("number in index")).collect();
            let [tile, offset, len, _time_us] = f[..] else { panic!("{}:{}: bad line", path.display(), line_no + 1) };
            let au = &data[offset as usize..(offset + len) as usize];
            assert!(dec.decode(au, units, &mut |p| {
                pictures += 1;
                damaged += p.damaged as u32;
                let s = (p.width, p.height);
                assert_eq!(*size.get_or_insert(s), s, "tile {tile}: picture size changed");
            }), "{}: access unit {units} (tile {tile}) rejected", path.display());
            units += 1;
        }
        eprintln!("{}: {units} access units, {pictures} pictures, {damaged} damaged, size {size:?}",
            path.display());
        assert!(pictures > 0 && damaged == 0);
        found += 1;
    }
    assert!(found > 0, "no .hevc recordings in {}", dir.display());
}
