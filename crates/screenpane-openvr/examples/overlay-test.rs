// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shows a sharp 3840x2160 test picture as a SteamVR overlay, flat or curved, to judge sharpness in the headset.
//!   overlay-test [--curve 0.0..1.0] [--width-m 1.6] [--distance-m 1.2] [--seconds 60]
//! The picture has 1 px and 2 px black/white line patches (horizontal and vertical), a 1 px checkerboard, a 1 px
//! border and a fine grid. Start SteamVR first.

use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ash::vk;
use screenpane_openvr::{ColorSpace, LayoutMover, Overlay, OverlayImage, Runtime, Universe, in_front_of, make_vulkan, yaw_matrix};
use tracing::{info, warn};

const W: u32 = 3840;
const H: u32 = 2160;

struct Args {
    curve: f32,
    width_m: f32,
    distance_m: f32,
    seconds: u64,
}

fn parse_args() -> Result<Args> {
    let mut a = Args { curve: 0.0, width_m: 1.6, distance_m: 1.2, seconds: 60 };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().with_context(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--curve" => a.curve = value()?.parse().context("--curve")?,
            "--width-m" => a.width_m = value()?.parse().context("--width-m")?,
            "--distance-m" => a.distance_m = value()?.parse().context("--distance-m")?,
            "--seconds" => a.seconds = value()?.parse().context("--seconds")?,
            _ => bail!("usage: overlay-test [--curve 0.0..1.0] [--width-m 1.6] [--distance-m 1.2] [--seconds 60]"),
        }
    }
    if !(0.0..=1.0).contains(&a.curve) {
        bail!("--curve must be in 0.0..1.0");
    }
    Ok(a)
}

fn put(img: &mut [u8], x: u32, y: u32, v: u8) {
    let i = ((y * W + x) * 4) as usize;
    img[i..i + 4].copy_from_slice(&[v, v, v, 255]);
}

/// A patch at (x0, y0), `size` square. `f(px, py)` is true for white.
fn patch(img: &mut [u8], x0: u32, y0: u32, size: u32, f: impl Fn(u32, u32) -> bool) {
    for py in 0..size {
        for px in 0..size {
            put(img, x0 + px, y0 + py, if f(px, py) { 255 } else { 0 });
        }
    }
}

/// The test picture, RGBA8, `W` x `H`.
fn test_picture() -> Vec<u8> {
    let mut img = vec![0u8; (W * H * 4) as usize];
    // Mid-gray background with a fine grid: a 1 px dark line every 16 px.
    for y in 0..H {
        for x in 0..W {
            put(&mut img, x, y, if x % 16 == 0 || y % 16 == 0 { 70 } else { 128 });
        }
    }
    // Patches: 1 px horizontal lines, 1 px vertical lines, 2 px horizontal, 2 px vertical, 1 px checkerboard.
    let size = 480;
    let y0 = (H - size) / 2;
    let gap = (W - 5 * size) / 6;
    patch(&mut img, gap, y0, size, |_, y| y % 2 == 0);
    patch(&mut img, 2 * gap + size, y0, size, |x, _| x % 2 == 0);
    patch(&mut img, 3 * gap + 2 * size, y0, size, |_, y| (y / 2) % 2 == 0);
    patch(&mut img, 4 * gap + 3 * size, y0, size, |x, _| (x / 2) % 2 == 0);
    patch(&mut img, 5 * gap + 4 * size, y0, size, |x, y| (x + y) % 2 == 0);
    // A 1 px white border on the outer pixels.
    for x in 0..W {
        put(&mut img, x, 0, 255);
        put(&mut img, x, H - 1, 255);
    }
    for y in 0..H {
        put(&mut img, 0, y, 255);
        put(&mut img, W - 1, y, 255);
    }
    img
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let args = parse_args()?;

    info!("step 1: start OpenVR as an overlay application");
    let rt = Rc::new(Runtime::start()?);
    let (state, state_name) = rt.scene_application_state()?;
    info!("scene application: state {state} ({state_name}), running: {}", rt.scene_app_running()?);
    for (index, class, controller_type) in rt.connected_devices()? {
        info!("device {index}: class {class}, controller type {controller_type:?}");
    }

    info!("step 2: Vulkan instance and device");
    let dev = make_vulkan(&rt)?;
    info!("using {}", dev.device_name);

    info!("step 3: make and upload the {W}x{H} test picture");
    let picture = test_picture();
    let image = OverlayImage::new(&dev.vk, W, H)?;
    let t = Instant::now();
    screenpane_render::upload_rgba_once(&dev.vk, image.image, W, H, &picture)?;
    // SteamVR needs TRANSFER_SRC_OPTIMAL at submit; the upload leaves COLOR_ATTACHMENT_OPTIMAL.
    LayoutMover::new(&dev.vk)?.move_image(image.image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL)?;
    info!("upload took {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    info!("step 4: create the overlay (curve {}, width {} m, {} m ahead)", args.curve, args.width_m, args.distance_m);
    let overlay = Overlay::create(&rt, "screenpane.overlay-test", "ScreenPane overlay test")?;
    overlay.set_width_meters(args.width_m)?;
    overlay.set_curvature(args.curve)?;
    overlay.set_texture_bounds(0.0, 0.0, 1.0, 1.0)?;
    overlay.set_sort_order(0)?;
    let head = match rt.hmd_pose(Universe::Standing)? {
        Some(h) => h,
        None => {
            warn!("no valid headset pose: placing the overlay 1.6 m above the floor, ahead of the origin");
            yaw_matrix(0.0, [0.0, 1.6, 0.0])
        }
    };
    overlay.set_transform_absolute(Universe::Standing, in_front_of(&head, args.distance_m))?;
    overlay.show()?;

    info!("step 5: SetOverlayTexture, then again about 60 times a second for {} s", args.seconds);
    let end = Instant::now() + Duration::from_secs(args.seconds);
    let (mut count, mut total, mut worst) = (0u32, Duration::ZERO, Duration::ZERO);
    let mut report = Instant::now();
    let mut first = true;
    while Instant::now() < end {
        let t = Instant::now();
        overlay.set_vulkan_texture(&dev.vk, image.image, W, H, OverlayImage::FORMAT, ColorSpace::Gamma)?;
        let took = t.elapsed();
        if first {
            info!("first SetOverlayTexture took {:.2} ms", took.as_secs_f64() * 1000.0);
            first = false;
        }
        count += 1;
        total += took;
        worst = worst.max(took);
        if report.elapsed() >= Duration::from_secs(1) {
            info!("SetOverlayTexture: {count} calls, average {:.2} ms, worst {:.2} ms",
                total.as_secs_f64() * 1000.0 / count as f64, worst.as_secs_f64() * 1000.0);
            (count, total, worst, report) = (0, Duration::ZERO, Duration::ZERO, Instant::now());
        }
        std::thread::sleep(Duration::from_millis(16));
    }

    info!("done: destroy the overlay, shut OpenVR down, then free Vulkan");
    drop(overlay);
    drop(rt);
    drop(image);
    drop(dev);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &[u8], x: u32, y: u32) -> u8 {
        img[((y * W + x) * 4) as usize]
    }

    #[test]
    fn picture_has_border_and_line_patches() {
        let img = test_picture();
        assert_eq!(img.len(), (W * H * 4) as usize);
        assert_eq!(px(&img, 0, 100), 255);
        assert_eq!(px(&img, W - 1, H - 1), 255);
        let size = 480;
        let gap = (W - 5 * size) / 6;
        let y0 = (H - size) / 2;
        // 1 px horizontal lines alternate per row; 2 px vertical lines alternate every 2 columns.
        assert_eq!((px(&img, gap + 5, y0), px(&img, gap + 5, y0 + 1)), (255, 0));
        let x4 = 4 * gap + 3 * size;
        assert_eq!((px(&img, x4, y0 + 5), px(&img, x4 + 1, y0 + 5), px(&img, x4 + 2, y0 + 5)), (255, 255, 0));
    }
}
