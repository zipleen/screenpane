// SPDX-License-Identifier: AGPL-3.0-or-later
//! Core test, end to end: the real app (`screenpane xr`) in XR with the committed test streams
//! (`fixtures/tiles-1080p`), nobody wearing the headset (`--always-draw`). It checks that the app starts as a SteamVR
//! overlay, decodes and draws the tiles, draws the menu and the dashboard tab, stops by itself, and that the
//! converted picture (`--snapshot`) shows each tile's colour in the right place.
//!
//! Needs SteamVR (the Frame), so it runs only with `SCREENPANE_XR_TEST=1` (`tools/frame-test.sh` sets it).
//! Elsewhere it prints SKIPPED and passes.

use std::path::PathBuf;
use std::process::Command;

/// Tile colours of the fixtures (`tools/make-fixtures.sh`), top to bottom.
const COLOURS: [[u8; 3]; 4] = [[0xC8, 0x28, 0x28], [0x28, 0xA0, 0x3C], [0x28, 0x46, 0xC8], [0xDC, 0xC8, 0x3C]];
const TILE_HEIGHT: usize = 272;

fn read_ppm(path: &std::path::Path) -> (usize, usize, Vec<u8>) {
    let data = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    // "P6\n<w> <h>\n255\n" then RGB bytes (apps/screenpane/src/xr.rs, write_ppm).
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        let end = at + data[at..].iter().position(|b| b.is_ascii_whitespace()).expect("PPM header");
        fields.push(String::from_utf8_lossy(&data[at..end]).into_owned());
        at = end + 1;
    }
    assert_eq!(fields[0], "P6");
    let (w, h): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    let rgb = data[at..].to_vec();
    assert_eq!(rgb.len(), w * h * 3, "PPM size");
    (w, h, rgb)
}

/// Checks the four tile colours, top to bottom, in the column that starts at pixel `x0`.
fn check_tiles(rgb: &[u8], w: usize, x0: usize) {
    for (tile, colour) in COLOURS.iter().enumerate() {
        // Corners of each tile, away from the moving white square and the black square.
        for (x, y) in [(x0 + 10, tile * TILE_HEIGHT + 10), (x0 + 1700, tile * TILE_HEIGHT + 250)] {
            let i = (y * w + x) * 3;
            let px = [rgb[i], rgb[i + 1], rgb[i + 2]];
            assert!(px.iter().zip(colour).all(|(a, b)| a.abs_diff(*b) <= 4),
                "tile {tile} at ({x}, {y}) is {px:?}, expected {colour:?}");
        }
    }
}

#[test]
fn xr_app_shows_the_test_streams() {
    if std::env::var("SCREENPANE_XR_TEST").as_deref() != Ok("1") {
        eprintln!("SKIPPED: needs SteamVR; run on the Frame with SCREENPANE_XR_TEST=1 (tools/frame-test.sh)");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("screenpane-core-xr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let snap = dir.join("snap.ppm");
    let out = Command::new(env!("CARGO_BIN_EXE_screenpane"))
        .args(["xr", "--clip-dir"]).arg(root.join("fixtures/tiles-1080p"))
        .args(["--seconds", "6", "--always-draw", "--snapshot-after", "3", "--keyboard", "off", "--menu-open", "--no-settings", "--stats-panel",
            "--measure"])
        .arg("--snapshot").arg(&snap)
        .env("NO_COLOR", "1")
        .output()
        .expect("running screenpane");
    let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "screenpane failed ({}):\n{log}", out.status);
    for want in ["OpenVR started as an overlay application", "dashboard tab", "canvas layout", "screen image",
        "snapshot saved", "done after", "menu image", "stats image"] {
        assert!(log.contains(want), "no \"{want}\" in the log:\n{log}");
    }
    assert!(!log.contains("menu:") && !log.contains("stats panel:"), "the menu or stats panel failed:\n{log}");
    let drawn: u32 = log.lines()
        .filter_map(|l| l.split("drawn ").nth(1)?.split(')').next()?.trim().parse::<u32>().ok())
        .sum();
    assert!(drawn >= 60, "only {drawn} frames drawn in 6 s:\n{log}");

    let (w, h, rgb) = read_ppm(&snap);
    assert_eq!((w, h), (1920, 4 * TILE_HEIGHT), "canvas size");
    check_tiles(&rgb, w, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Core test: two feeds side by side (ADR 0011, step 6). Two clip sources stand in for two Macs: the canvas has two
/// columns and each half of the snapshot shows the fixture's tile colours. Frame only (`SCREENPANE_XR_TEST=1`).
#[test]
fn xr_app_shows_two_feeds_side_by_side() {
    if std::env::var("SCREENPANE_XR_TEST").as_deref() != Ok("1") {
        eprintln!("SKIPPED: needs SteamVR; run on the Frame with SCREENPANE_XR_TEST=1 (tools/frame-test.sh)");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("screenpane-core-xr2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let snap = dir.join("snap.ppm");
    let clips = root.join("fixtures/tiles-1080p");
    let out = Command::new(env!("CARGO_BIN_EXE_screenpane"))
        .args(["xr", "--clip-dir"]).arg(&clips)
        .arg("--clip-dir2").arg(&clips)
        .args(["--seconds", "6", "--always-draw", "--snapshot-after", "3", "--keyboard", "off", "--no-settings"])
        .arg("--snapshot").arg(&snap)
        .env("NO_COLOR", "1")
        .output()
        .expect("running screenpane");
    let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "screenpane failed ({}):\n{log}", out.status);
    for want in ["canvas layout", "n: 2", "snapshot saved", "done after"] {
        assert!(log.contains(want), "no \"{want}\" in the log:\n{log}");
    }
    let (w, h, rgb) = read_ppm(&snap);
    assert_eq!((w, h), (2 * 1920, 4 * TILE_HEIGHT), "canvas size");
    check_tiles(&rgb, w, 0);
    check_tiles(&rgb, w, 1920);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Core test: the Mac's sound can play on the Frame: libfdk-aac loads (AAC-ELD decoder) and there is an audio
/// output device, from an ssh session like `tools/frame.sh run`. Frame only (`SCREENPANE_XR_TEST=1`).
#[test]
fn audio_can_play_on_the_frame() {
    if std::env::var("SCREENPANE_XR_TEST").as_deref() != Ok("1") {
        eprintln!("SKIPPED: Frame only; run with SCREENPANE_XR_TEST=1 (tools/frame-test.sh)");
        return;
    }
    pippin_core::audio::aac::Decoder::new().expect("AAC-ELD decoder (libfdk-aac)");
    let player = pippin_core::audio::Player::new().expect("audio output");
    // 10 ms of a quiet 440 Hz tone (48 kHz stereo), as one packet would bring.
    let pcm: Vec<i16> = (0..480).flat_map(|i| {
        let v = ((i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 500.0) as i16;
        [v, v]
    }).collect();
    player.push(&pcm);
    player.flush();
}

/// Core test: the launcher (`tools/ScreenPane`, what the Steam library runs) starts the app in XR with no terminal,
/// and the app waits on the Connect page for the password (it draws the menu, and stops by itself here).
/// Frame only (`SCREENPANE_XR_TEST=1`).
#[test]
fn launcher_starts_on_the_connect_page() {
    if std::env::var("SCREENPANE_XR_TEST").as_deref() != Ok("1") {
        eprintln!("SKIPPED: needs SteamVR; run on the Frame with SCREENPANE_XR_TEST=1 (tools/frame-test.sh)");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let logs = std::env::temp_dir().join(format!("screenpane-launcher-{}", std::process::id()));
    let status = Command::new(root.join("tools/ScreenPane"))
        .args(["--seconds", "4", "--always-draw", "--keyboard", "off", "--no-settings"])
        .env("SCREENPANE_APP", env!("CARGO_BIN_EXE_screenpane"))
        .env("SCREENPANE_LOG_DIR", &logs)
        .env("NO_COLOR", "1")
        .status()
        .expect("running tools/ScreenPane");
    let log_file = std::fs::read_dir(&logs).expect("log folder").filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("run-")).expect("a run log").path();
    let log = std::fs::read_to_string(&log_file).unwrap();
    assert!(status.success(), "launcher failed ({status}):\n{log}");
    for want in ["waiting for the password on the Connect page", "menu image", "done after"] {
        assert!(log.contains(want), "no \"{want}\" in the log:\n{log}");
    }
    assert!(!log.contains("menu:"), "the menu failed:\n{log}");
    let _ = std::fs::remove_dir_all(&logs);
}
